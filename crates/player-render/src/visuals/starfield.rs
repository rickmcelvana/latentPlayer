//! Starfield warp: flying through a field of stars at warp, past a nebula,
//! toward a bright core (2026-12-03). The gallery's fifth scene.
//!
//! - **The spectrum wraps round the view**: bass straight down, treble
//!   straight up, mirrored left and right, and a star is as bright as its
//!   direction's band -- so a bass-heavy passage lights the floor of the
//!   field and cymbals the ceiling.
//! - **Loudness is the speed**, and the streaks lengthen with it as motion
//!   blur would; **an onset is a surge** (decision 43's idempotent envelope)
//!   that the speed follows smoothly rather than jumping to.
//! - **A believed beat** swells the core and the stars (decision 45); **the
//!   bass** burns the core; **the centroid** colours the nebula and tints the
//!   stars through the shared [`palette`].
//!
//! The speed is bounded and eased on purpose: this is the second visual here
//! that flies, and the tunnel's comfort (confirmed live) is the reason a surge
//! eases in over a quarter-second rather than lurching.
//!
//! No DSP (decision 2): the bands are resampled onto 32 frequencies and
//! followed. Nothing measured draws nothing; a feed that stops holds still.

use crate::attachments::{background, shader_source, target_is_srgb};
use crate::visual::{Gpu, Musical, Visual, VisualFrame};

use super::march::{march_size, MarchTarget, MARCH_FORMAT};
use super::palette::hue_for_centroid;
use super::scale::{gain_db, normalise};

/// The spectrum axis wrapped round the view, bottom to top.
const POINTS: usize = 32;
const LOW_HZ: f32 = 40.0;
const HIGH_HZ: f32 = 12_000.0;

/// How fast star brightness follows its band, per second.
const ATTACK_RATE: f32 = 12.0;
const RELEASE_RATE: f32 = 3.0;

/// The onset envelope's fall, per second.
const ONSET_DECAY: f32 = 2.2;

/// Travel speed in depth units a second: cruising when quiet, at full warp
/// when loud, plus the surge an onset adds.
const SPEED_QUIET: f32 = 1.4;
const SPEED_LOUD: f32 = 5.5;
const SPEED_SURGE: f32 = 3.0;
/// How the speed eases toward its target, per second: a surge takes a
/// quarter-second to build and a second or so to settle.
const SPEED_ATTACK: f32 = 4.0;
const SPEED_RELEASE: f32 = 1.2;
/// The streak is how far a star travelled in this long, in seconds.
const EXPOSURE: f32 = 0.09;

/// How far away a star is born, in depth units: `DEPTH` in the shader.
const DEPTH: f32 = 8.0;
/// Where the travel clock wraps: a whole number of star lifetimes, so no star
/// jumps when it does.
const CLOCK_WRAP: f32 = DEPTH * 1_000.0;

/// The field's slow roll, radians a second.
const ROLL_RATE: f32 = 0.02;

/// How fast the core follows the bass, per second.
const BASS_ATTACK: f32 = 10.0;
const BASS_RELEASE: f32 = 2.5;

/// The most fragments the pass may cost.
const MAX_MARCH_PIXELS: f32 = 3_700_000.0;

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct SceneUniform {
    /// `[aspect, srgb_target, seconds, has_spectrum]`.
    view: [f32; 4],
    /// `[travel clock, streak length, roll, pixel size]`.
    motion: [f32; 4],
    /// `[hue, onset envelope, beat swell, bass]`.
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

/// The speed the field is heading for, at a loudness and an onset envelope.
fn target_speed(loudness: f32, energy: f32) -> f32 {
    SPEED_QUIET
        + (SPEED_LOUD - SPEED_QUIET) * loudness.clamp(0.0, 1.0)
        + SPEED_SURGE * energy.clamp(0.0, 1.0)
}

/// The bass, 0..1: the lowest quarter of the axis.
fn bass_of(levels: &[f32; POINTS]) -> f32 {
    let low = &levels[..POINTS / 4];
    low.iter().sum::<f32>() / low.len() as f32
}

fn loudness_of(levels: &[f32; POINTS]) -> f32 {
    levels.iter().sum::<f32>() / POINTS as f32
}

pub struct StarfieldWarp {
    march_pipeline: wgpu::RenderPipeline,
    upscale_pipeline: wgpu::RenderPipeline,
    scene_buffer: wgpu::Buffer,
    march_bind_group: wgpu::BindGroup,
    target: MarchTarget,
    levels: [f32; POINTS],
    bass: f32,
    speed: f32,
    measured: bool,
    clock: f32,
    seconds: f32,
    energy: f32,
    width: u32,
    height: u32,
    srgb: f32,
}

impl StarfieldWarp {
    pub(crate) fn new(gpu: &Gpu, width: u32, height: u32) -> Self {
        let Gpu { device, format, .. } = *gpu;
        let srgb = target_is_srgb(format);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("starfield-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_source(include_str!("starfield.wgsl"))),
        });
        let scene_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("starfield-scene"),
            size: std::mem::size_of::<SceneUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let march_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("starfield-march-layout"),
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
            label: Some("starfield-march-bind-group"),
            layout: &march_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: scene_buffer.as_entire_binding(),
            }],
        });
        let target = MarchTarget::new(device, "starfield-march", width, height, MAX_MARCH_PIXELS);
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
        let march_pipeline = pipeline("starfield-march", &march_layout, "fs_march", MARCH_FORMAT);
        let upscale_pipeline = pipeline("starfield-upscale", target.layout(), "fs_upscale", format);

        Self {
            march_pipeline,
            upscale_pipeline,
            scene_buffer,
            march_bind_group,
            target,
            levels: [0.0; POINTS],
            bass: 0.0,
            speed: SPEED_QUIET,
            measured: false,
            clock: 0.0,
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
            // The first measurement is taken whole: a listen opens already
            // under way, not on an empty sky gathering speed.
            self.levels = *measured;
            self.bass = bass_of(measured);
            self.speed = target_speed(loudness_of(measured), 0.0);
        }
        for (level, target) in self.levels.iter_mut().zip(measured) {
            *level = follow(*level, *target, seconds, ATTACK_RATE, RELEASE_RATE);
        }
        self.bass = follow(
            self.bass,
            bass_of(measured),
            seconds,
            BASS_ATTACK,
            BASS_RELEASE,
        );
        self.energy = (self.energy - ONSET_DECAY * seconds).max(musical.onset.clamp(0.0, 1.0));
        self.speed = follow(
            self.speed,
            target_speed(loudness_of(&self.levels), self.energy),
            seconds,
            SPEED_ATTACK,
            SPEED_RELEASE,
        );
        self.clock = (self.clock + self.speed * seconds) % CLOCK_WRAP;
        self.seconds += seconds;
        self.measured = true;
    }

    fn uniform(&self, musical: &Musical) -> SceneUniform {
        let aspect = self.width as f32 / self.height.max(1) as f32;
        let (_, march_height) = march_size(self.width, self.height, MAX_MARCH_PIXELS);
        SceneUniform {
            view: [
                aspect,
                self.srgb,
                self.seconds % 20_000.0,
                if self.measured { 1.0 } else { 0.0 },
            ],
            motion: [
                self.clock,
                self.speed * EXPOSURE,
                (self.seconds * ROLL_RATE) % std::f32::consts::TAU,
                2.0 / march_height.max(1) as f32,
            ],
            light: [
                hue_for_centroid(musical.centroid_hz),
                self.energy,
                beat_swell(musical),
                self.bass,
            ],
            extra: [loudness_of(&self.levels), 0.0, 0.0, 0.0],
            levels: std::array::from_fn(|v| std::array::from_fn(|j| self.levels[v * 4 + j])),
        }
    }
}

impl Visual for StarfieldWarp {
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
            label: Some("starfield-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("starfield-march-pass"),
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
                label: Some("starfield-upscale-pass"),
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

    #[test]
    fn the_axis_runs_bass_to_treble() {
        let centres: Vec<f32> = (0..64)
            .map(|i| 20.0 * 1000f32.powf(i as f32 / 63.0))
            .collect();
        let levels: Vec<f32> = centres
            .iter()
            .map(|hz| if *hz < 150.0 { 0.0 } else { -72.0 })
            .collect();
        let frame = VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0).with_spectrum(&levels, &centres);
        let row = resample(&frame).expect("a spectrum");
        assert!(row[0] > 0.9 && row[POINTS - 1] < 0.01);
        assert!(bass_of(&row) > 0.5);
        assert!(resample(&VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0)).is_none());
    }

    #[test]
    fn the_speed_is_bounded() {
        assert_eq!(target_speed(0.0, 0.0), SPEED_QUIET);
        assert_eq!(target_speed(5.0, 5.0), SPEED_LOUD + SPEED_SURGE);
    }

    #[test]
    fn a_surge_eases_in_rather_than_jumping() {
        let one_frame = follow(0.0, 1.0, 1.0 / 60.0, SPEED_ATTACK, SPEED_RELEASE);
        assert!(one_frame < 0.07, "a frame took {one_frame} of a surge");
        let quarter = follow(0.0, 1.0, 0.25, SPEED_ATTACK, SPEED_RELEASE);
        assert!(quarter > 0.6, "a quarter-second took only {quarter}");
    }

    #[test]
    fn the_clock_wraps_on_a_star_lifetime() {
        const { assert!(CLOCK_WRAP % DEPTH == 0.0) };
    }
}
