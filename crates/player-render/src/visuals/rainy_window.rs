//! Rainy city window: a city at night seen out of focus through a rain-streaked
//! window (2026-12-03). The gallery's fourth scene, and its first drawn
//! entirely in the plane of the glass rather than in a world with a camera.
//!
//! - **The skyline is the equaliser.** Thirty buildings across the view, one
//!   band each, bass at the left; each building's windows light floor by floor
//!   up to its band's level, with enough unevenness that it reads as a city
//!   rather than as bars.
//! - **Loudness drives the traffic** -- headlights one way, tail lights the
//!   other, reflected in the wet street -- on a clock integrated in seconds.
//! - **The mids and treble are the rain**: how many drops are running and how
//!   many beads sit on the glass, followed slowly so the weather changes
//!   rather than flickers. Each drop is a lens showing the city sharp and
//!   upside down, and running drops wipe a clear trail through the fog.
//! - **Onsets flicker the neon signs** (decision 43's idempotent envelope),
//!   whose colour is **the centroid**'s, through the shared [`palette`]; **a
//!   believed beat** makes the streetlamps breathe (decision 45).
//!
//! No DSP (decision 2): the bands are resampled onto 32 frequencies and
//! followed. Nothing measured draws nothing; a feed that stops holds still.

use crate::attachments::{background, shader_source, target_is_srgb};
use crate::visual::{Gpu, Musical, Visual, VisualFrame};

use super::march::{MarchTarget, MARCH_FORMAT};
use super::palette::hue_for_centroid;
use super::scale::{gain_db, normalise};

/// The spectrum axis the skyline is laid along, left to right.
const POINTS: usize = 32;
const LOW_HZ: f32 = 40.0;
const HIGH_HZ: f32 = 12_000.0;

/// How fast the lit floors follow their bands, per second.
const ATTACK_RATE: f32 = 14.0;
const RELEASE_RATE: f32 = 3.5;

/// How fast the weather follows the music, per second: rain thickens and
/// eases over seconds, never frame to frame.
const RAIN_ATTACK: f32 = 1.2;
const RAIN_RELEASE: f32 = 0.5;

/// The onset envelope's fall, per second.
const ONSET_DECAY: f32 = 3.0;

/// Traffic speed, in window-heights a second at the clock's unit rate, quiet
/// and loud.
const TRAFFIC_QUIET: f32 = 0.12;
const TRAFFIC_LOUD: f32 = 0.5;

/// The most fragments the pass may cost: the city is evaluated once per pixel
/// and again inside every drop, which is cheap next to the raymarched visuals
/// but drawn at full resolution matters here -- a drop is a few pixels across.
const MAX_MARCH_PIXELS: f32 = 3_700_000.0;

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct SceneUniform {
    /// `[aspect, srgb_target, seconds, has_spectrum]`.
    view: [f32; 4],
    /// `[hue, onset envelope, beat swell, traffic clock]`.
    light: [f32; 4],
    /// `[rain density, 0, 0, 0]`.
    rain: [f32; 4],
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

/// How hard it rains for a resampled spectrum: the mids and treble, the
/// hiss-and-patter part of the music, 0..1.
fn rain_for(levels: &[f32; POINTS]) -> f32 {
    let upper = &levels[POINTS / 2..];
    (upper.iter().sum::<f32>() / upper.len() as f32 * 1.3).clamp(0.0, 1.0)
}

pub struct RainyWindow {
    march_pipeline: wgpu::RenderPipeline,
    upscale_pipeline: wgpu::RenderPipeline,
    scene_buffer: wgpu::Buffer,
    march_bind_group: wgpu::BindGroup,
    target: MarchTarget,
    levels: [f32; POINTS],
    rain: f32,
    measured: bool,
    traffic: f32,
    seconds: f32,
    energy: f32,
    width: u32,
    height: u32,
    srgb: f32,
}

impl RainyWindow {
    pub(crate) fn new(gpu: &Gpu, width: u32, height: u32) -> Self {
        let Gpu { device, format, .. } = *gpu;
        let srgb = target_is_srgb(format);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rainy-window-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_source(include_str!("rainy_window.wgsl"))),
        });
        let scene_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rainy-window-scene"),
            size: std::mem::size_of::<SceneUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let march_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rainy-window-march-layout"),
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
            label: Some("rainy-window-march-bind-group"),
            layout: &march_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: scene_buffer.as_entire_binding(),
            }],
        });
        let target = MarchTarget::new(
            device,
            "rainy-window-march",
            width,
            height,
            MAX_MARCH_PIXELS,
        );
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
        let march_pipeline = pipeline(
            "rainy-window-march",
            &march_layout,
            "fs_march",
            MARCH_FORMAT,
        );
        let upscale_pipeline = pipeline(
            "rainy-window-upscale",
            target.layout(),
            "fs_upscale",
            format,
        );

        Self {
            march_pipeline,
            upscale_pipeline,
            scene_buffer,
            march_bind_group,
            target,
            levels: [0.0; POINTS],
            rain: 0.0,
            measured: false,
            traffic: 0.0,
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
            // The first measurement is taken whole: a listen should open on a
            // lit city in the rain, not on darkness slowly filling in.
            self.levels = *measured;
            self.rain = rain_for(measured);
        }
        for (level, target) in self.levels.iter_mut().zip(measured) {
            *level = follow(*level, *target, seconds, ATTACK_RATE, RELEASE_RATE);
        }
        self.rain = follow(
            self.rain,
            rain_for(measured),
            seconds,
            RAIN_ATTACK,
            RAIN_RELEASE,
        );
        self.energy = (self.energy - ONSET_DECAY * seconds).max(musical.onset.clamp(0.0, 1.0));
        let loudness = self.levels.iter().sum::<f32>() / POINTS as f32;
        self.traffic += seconds * (TRAFFIC_QUIET + (TRAFFIC_LOUD - TRAFFIC_QUIET) * loudness);
        self.seconds += seconds;
        self.measured = true;
    }

    fn uniform(&self, musical: &Musical) -> SceneUniform {
        let aspect = self.width as f32 / self.height.max(1) as f32;
        SceneUniform {
            // Both clocks wrapped far out, where a jump would take hours of
            // listening to reach, to keep them exact in `f32`.
            view: [
                aspect,
                self.srgb,
                self.seconds % 20_000.0,
                if self.measured { 1.0 } else { 0.0 },
            ],
            light: [
                hue_for_centroid(musical.centroid_hz),
                self.energy,
                beat_swell(musical),
                self.traffic % 20_000.0,
            ],
            rain: [self.rain, 0.0, 0.0, 0.0],
            levels: std::array::from_fn(|v| std::array::from_fn(|j| self.levels[v * 4 + j])),
        }
    }
}

impl Visual for RainyWindow {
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
            label: Some("rainy-window-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rainy-window-march-pass"),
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
                label: Some("rainy-window-upscale-pass"),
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

    fn spectrum(low_only: bool) -> (Vec<f32>, Vec<f32>) {
        let centres: Vec<f32> = (0..64)
            .map(|i| 20.0 * 1000f32.powf(i as f32 / 63.0))
            .collect();
        let levels = centres
            .iter()
            .map(|hz| {
                if (*hz < 150.0) == low_only {
                    0.0
                } else {
                    -72.0
                }
            })
            .collect();
        (levels, centres)
    }

    #[test]
    fn the_skyline_reads_the_spectrum_left_to_right() {
        let (levels, centres) = spectrum(true);
        let frame = VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0).with_spectrum(&levels, &centres);
        let row = resample(&frame).expect("a spectrum");
        assert!(row[0] > 0.9, "bass at the left: {}", row[0]);
        assert!(
            row[POINTS - 1] < 0.01,
            "no treble at the right: {}",
            row[POINTS - 1]
        );
        assert!(resample(&VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0)).is_none());
    }

    #[test]
    fn the_rain_is_the_upper_half_of_the_spectrum() {
        let (bass, centres) = spectrum(true);
        let (bright, _) = spectrum(false);
        let bass_row =
            resample(&VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0).with_spectrum(&bass, &centres))
                .expect("a spectrum");
        let bright_row = resample(
            &VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0).with_spectrum(&bright, &centres),
        )
        .expect("a spectrum");
        assert!(rain_for(&bass_row) < 0.05, "bass alone is a dry night");
        assert!(rain_for(&bright_row) > 0.9, "bright material is a downpour");
    }

    #[test]
    fn the_weather_changes_over_seconds_not_frames() {
        let one_frame = follow(0.0, 1.0, 1.0 / 60.0, RAIN_ATTACK, RAIN_RELEASE);
        assert!(one_frame < 0.03, "a frame moved the rain {one_frame}");
        let five_seconds = follow(0.0, 1.0, 5.0, RAIN_ATTACK, RAIN_RELEASE);
        assert!(five_seconds > 0.99);
    }
}
