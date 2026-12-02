//! Deep sea: the open water far below the surface, lit by what lives there
//! (2026-12-03). The gallery's sixth scene.
//!
//! - **Twelve jellyfish are the spectrum**, bass at the left -- and bigger, as
//!   a low note is a big thing -- each glowing as bright as its band.
//! - **A believed beat** contracts their bells together (decision 45); with no
//!   beat to keep, each jelly swims on a slow rhythm of its own, so a quiet
//!   passage is calm rather than frozen.
//! - **Loudness is the current** the marine snow drifts on, integrated in
//!   seconds; **an onset** makes the plankton among it flash (decision 43's
//!   idempotent envelope); **the treble** twinkles the anemones on the floor
//!   and shimmers the god rays; **the centroid** is the bioluminescence's
//!   colour through the shared [`palette`].
//!
//! No DSP (decision 2): the bands are resampled onto 32 frequencies and
//! followed. Nothing measured draws nothing; a feed that stops holds still.

use crate::attachments::{background, shader_source, target_is_srgb};
use crate::visual::{Gpu, Musical, Visual, VisualFrame};

use super::march::{march_size, MarchTarget, MARCH_FORMAT};
use super::palette::hue_for_centroid;
use super::scale::{gain_db, normalise};

/// The spectrum axis the jellyfish are laid along, left to right.
const POINTS: usize = 32;
const LOW_HZ: f32 = 40.0;
const HIGH_HZ: f32 = 12_000.0;

/// How fast a jelly's glow follows its band, per second: bioluminescence
/// brightens quickly and fades over a moment.
const ATTACK_RATE: f32 = 10.0;
const RELEASE_RATE: f32 = 2.5;

/// The onset envelope's fall, per second: a plankton flash dies in under half
/// a second.
const ONSET_DECAY: f32 = 2.5;

/// The current, in window-heights a second, quiet and loud. Slow on purpose:
/// this is deep water.
const CURRENT_QUIET: f32 = 0.01;
const CURRENT_LOUD: f32 = 0.06;
/// How the current eases toward the music, per second.
const CURRENT_RATE: f32 = 0.8;

/// How fast the treble follows, per second.
const TREBLE_ATTACK: f32 = 8.0;
const TREBLE_RELEASE: f32 = 2.0;

/// The most fragments the pass may cost.
const MAX_MARCH_PIXELS: f32 = 3_700_000.0;

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct SceneUniform {
    /// `[aspect, srgb_target, seconds, has_spectrum]`.
    view: [f32; 4],
    /// `[current clock, pixel size, beat confidence, 0]`.
    motion: [f32; 4],
    /// `[hue, onset envelope, beat swell, treble]`.
    light: [f32; 4],
    /// `[loudness, 0, 0, 0]`.
    extra: [f32; 4],
    levels: [[f32; 4]; POINTS / 4],
}

fn axis_frequencies() -> [f32; POINTS] {
    std::array::from_fn(|i| LOW_HZ * (HIGH_HZ / LOW_HZ).powf(i as f32 / (POINTS - 1) as f32))
}

/// The frame's bands on this visual's axis, 0..1 on the shared display scale,
/// or `None` with no spectrum.
fn resample(frame: &VisualFrame) -> Option<[f32; POINTS]> {
    if frame.levels.len() < 2 || frame.band_centres.len() != frame.levels.len() {
        return None;
    }
    let offset = gain_db(frame.gain);
    let frequencies = axis_frequencies();
    Some(std::array::from_fn(|i| {
        match frame.band_position(frequencies[i]) {
            Some(position) => {
                let low = position.floor() as usize;
                let high = (low + 1).min(frame.levels.len() - 1);
                let fraction = position - low as f32;
                let db = frame.levels[low] * (1.0 - fraction) + frame.levels[high] * fraction;
                normalise(db, offset)
            }
            None => 0.0,
        }
    }))
}

fn follow(current: f32, target: f32, seconds: f32, attack: f32, release: f32) -> f32 {
    let rate = if target > current { attack } else { release };
    current + (target - current) * (1.0 - (-rate * seconds.max(0.0)).exp())
}

fn beat_swell(musical: &Musical) -> f32 {
    if musical.bpm <= 0.0 {
        return 0.0;
    }
    let swell = ((std::f32::consts::TAU * musical.beat_phase).cos() + 1.0) * 0.5;
    musical.beat_confidence.clamp(0.0, 1.0) * swell
}

/// The treble, 0..1: the top quarter of the axis.
fn treble_of(levels: &[f32; POINTS]) -> f32 {
    let high = &levels[POINTS * 3 / 4..];
    high.iter().sum::<f32>() / high.len() as f32
}

fn loudness_of(levels: &[f32; POINTS]) -> f32 {
    levels.iter().sum::<f32>() / POINTS as f32
}

fn current_for(loudness: f32) -> f32 {
    CURRENT_QUIET + (CURRENT_LOUD - CURRENT_QUIET) * loudness.clamp(0.0, 1.0)
}

pub struct DeepSea {
    march_pipeline: wgpu::RenderPipeline,
    upscale_pipeline: wgpu::RenderPipeline,
    scene_buffer: wgpu::Buffer,
    march_bind_group: wgpu::BindGroup,
    target: MarchTarget,
    levels: [f32; POINTS],
    treble: f32,
    current: f32,
    measured: bool,
    drift: f32,
    seconds: f32,
    energy: f32,
    width: u32,
    height: u32,
    srgb: f32,
}

impl DeepSea {
    pub(crate) fn new(gpu: &Gpu, width: u32, height: u32) -> Self {
        let Gpu { device, format, .. } = *gpu;
        let srgb = target_is_srgb(format);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("deep-sea-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_source(include_str!("deep_sea.wgsl"))),
        });
        let scene_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("deep-sea-scene"),
            size: std::mem::size_of::<SceneUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let march_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("deep-sea-march-layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let march_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("deep-sea-march-bind-group"),
            layout: &march_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: scene_buffer.as_entire_binding(),
            }],
        });
        let target = MarchTarget::new(device, "deep-sea-march", width, height, MAX_MARCH_PIXELS);
        let pipeline = |label: &str,
                        layout: &wgpu::BindGroupLayout,
                        entry: &str,
                        colour: wgpu::TextureFormat| {
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: colour,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let march_pipeline = pipeline("deep-sea-march", &march_layout, "fs_march", MARCH_FORMAT);
        let upscale_pipeline = pipeline("deep-sea-upscale", target.layout(), "fs_upscale", format);

        Self {
            march_pipeline,
            upscale_pipeline,
            scene_buffer,
            march_bind_group,
            target,
            levels: [0.0; POINTS],
            treble: 0.0,
            current: CURRENT_QUIET,
            measured: false,
            drift: 0.0,
            seconds: 0.0,
            energy: 0.0,
            width: width.max(1),
            height: height.max(1),
            srgb,
        }
    }

    fn advance(&mut self, measured: &[f32; POINTS], musical: &Musical, seconds: f32) {
        let seconds = seconds.max(0.0);
        if !self.measured {
            // The first measurement is taken whole: a listen opens on lit
            // water, not on darkness slowly filling in.
            self.levels = *measured;
            self.treble = treble_of(measured);
            self.current = current_for(loudness_of(measured));
        }
        for (level, target) in self.levels.iter_mut().zip(measured) {
            *level = follow(*level, *target, seconds, ATTACK_RATE, RELEASE_RATE);
        }
        self.treble = follow(
            self.treble,
            treble_of(measured),
            seconds,
            TREBLE_ATTACK,
            TREBLE_RELEASE,
        );
        self.energy = (self.energy - ONSET_DECAY * seconds).max(musical.onset.clamp(0.0, 1.0));
        self.current = follow(
            self.current,
            current_for(loudness_of(&self.levels)),
            seconds,
            CURRENT_RATE,
            CURRENT_RATE,
        );
        self.drift = (self.drift + self.current * seconds) % 1_000.0;
        self.seconds += seconds;
        self.measured = true;
    }

    fn uniform(&self, musical: &Musical) -> SceneUniform {
        let aspect = self.width as f32 / self.height.max(1) as f32;
        let (_, march_height) = march_size(self.width, self.height, MAX_MARCH_PIXELS);
        let confidence = if musical.bpm > 0.0 {
            musical.beat_confidence.clamp(0.0, 1.0)
        } else {
            0.0
        };
        SceneUniform {
            view: [
                aspect,
                self.srgb,
                self.seconds % 20_000.0,
                if self.measured { 1.0 } else { 0.0 },
            ],
            motion: [
                self.drift,
                1.0 / march_height.max(1) as f32,
                confidence,
                0.0,
            ],
            light: [
                hue_for_centroid(musical.centroid_hz),
                self.energy,
                beat_swell(musical),
                self.treble,
            ],
            extra: [loudness_of(&self.levels), 0.0, 0.0, 0.0],
            levels: std::array::from_fn(|v| std::array::from_fn(|j| self.levels[v * 4 + j])),
        }
    }
}

impl Visual for DeepSea {
    fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) {
        if width == 0 || height == 0 || (width == self.width && height == self.height) {
            return;
        }
        self.width = width;
        self.height = height;
        self.target.resize(gpu.device, width, height);
    }

    fn draw(
        &mut self,
        gpu: &Gpu,
        target: &wgpu::TextureView,
        frame: &VisualFrame,
    ) -> wgpu::CommandBuffer {
        let Gpu {
            device,
            queue,
            format,
        } = *gpu;
        if let Some(levels) = resample(frame) {
            self.advance(&levels, &frame.musical, frame.elapsed_seconds);
        }
        queue.write_buffer(
            &self.scene_buffer,
            0,
            bytemuck::bytes_of(&self.uniform(&frame.musical)),
        );
        self.target.write_present(queue, self.srgb);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("deep-sea-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("deep-sea-march-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.target.view(),
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.march_pipeline);
            pass.set_bind_group(0, Some(&self.march_bind_group), &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("deep-sea-upscale-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(background(format)),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.upscale_pipeline);
            pass.set_bind_group(0, Some(self.target.bind_group()), &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(low_only: bool) -> [f32; POINTS] {
        let centres: Vec<f32> = (0..64)
            .map(|i| 20.0 * 1000f32.powf(i as f32 / 63.0))
            .collect();
        let levels: Vec<f32> = centres
            .iter()
            .map(|hz| {
                if (*hz < 150.0) == low_only {
                    0.0
                } else {
                    -72.0
                }
            })
            .collect();
        let frame = VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0).with_spectrum(&levels, &centres);
        resample(&frame).expect("a spectrum")
    }

    #[test]
    fn the_jellies_read_the_spectrum_left_to_right() {
        let bass = row(true);
        assert!(bass[0] > 0.9 && bass[POINTS - 1] < 0.01);
        assert!(treble_of(&bass) < 0.01);
        assert!(treble_of(&row(false)) > 0.9);
        assert!(resample(&VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0)).is_none());
    }

    #[test]
    fn the_current_is_slow_and_bounded() {
        assert_eq!(current_for(0.0), CURRENT_QUIET);
        assert!((current_for(4.0) - CURRENT_LOUD).abs() < 1e-6);
        let one_frame = follow(0.0, 1.0, 1.0 / 60.0, CURRENT_RATE, CURRENT_RATE);
        assert!(one_frame < 0.02, "a frame moved the current {one_frame}");
    }

    #[test]
    fn no_tempo_means_no_beat_to_keep() {
        let musical = Musical {
            bpm: 0.0,
            beat_confidence: 1.0,
            beat_phase: 0.0,
            ..Musical::default()
        };
        assert_eq!(beat_swell(&musical), 0.0);
    }
}
