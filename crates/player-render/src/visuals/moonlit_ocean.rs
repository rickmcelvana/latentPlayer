//! Moonlit ocean: open sea at night under a low moon (2026-12-02). The
//! gallery's second scene, after Night drive.
//!
//! **The sea is the music's spectrum.** A real sea is a spectrum of
//! wavelengths, so this one is twelve wave trains from a long swell to fine
//! chop, and each one's height follows one band of the analyser: bass is the
//! swell, the mids the waves, treble the ripples. Every train moves at the
//! speed deep water moves a wave of its length (`omega = sqrt(g k)`), so a bass
//! swell rolls in slowly and treble chop skitters -- which is what makes it
//! read as water rather than as a graph.
//!
//! - **The moon's path is a reflection**, not a painted stripe: the shader
//!   reflects the sky, moon included, in the waves, so the glitter breaks up
//!   exactly as the music roughens the surface. Treble sharpens the glints.
//! - **Onsets throw foam** on the highest crests (decision 43's idempotent
//!   envelope), **a believed beat** lifts the swell and widens the moon's halo
//!   (decision 45), **the treble** sets the stars twinkling, **loudness**
//!   speeds the sea a little, and **the centroid** tints the horizon.
//!
//! No DSP (decision 2): the bands are resampled onto twelve frequencies and
//! followed in seconds. Nothing measured draws nothing; a feed that stops
//! holds the sea still.

use wgpu::util::DeviceExt;

use crate::attachments::{
    background, shader_source, target_is_srgb, targets, DEPTH_FORMAT, SAMPLE_COUNT,
};
use crate::camera;
use crate::visual::{Gpu, Musical, Visual, VisualFrame};

use super::palette::hue_for_centroid;
use super::scale::{gain_db, normalise};

/// How many wave trains, from the longest to the shortest, and the frequency
/// each one listens to.
const WAVES: usize = 12;
const LOW_HZ: f32 = 45.0;
const HIGH_HZ: f32 = 11_000.0;

/// The longest and shortest wavelengths, in world units (call them metres).
const LONGEST: f32 = 26.0;
const SHORTEST: f32 = 0.18;

/// Each wave's height at full level, as a steepness (`amplitude * k`): low
/// enough that the sum never folds over itself, high enough that a loud band is
/// plainly a wave. With twelve trains the tallest possible crest is about a
/// metre, safely under [`EYE_HEIGHT`].
const STEEPNESS: f32 = 0.075;

/// How much of each wave a silent band still leaves: the sea is never a mirror
/// while music plays.
const CALM: f32 = 0.12;

/// How deep water sets a wave's speed, scaled so the swell rolls rather than
/// races at this scene's scale.
const GRAVITY: f32 = 9.81;
const TIME_SCALE: f32 = 0.55;

/// Followers and the onset envelope, per second.
const ATTACK_RATE: f32 = 10.0;
const RELEASE_RATE: f32 = 2.0;
const ONSET_DECAY: f32 = 2.2;

/// How much a believed beat lifts every wave.
const BEAT_LIFT: f32 = 0.18;

/// The camera: a little above the water, looking out to a horizon just above
/// the middle of the frame, with a slow drift.
const EYE_HEIGHT: f32 = 2.4;
const LOOK_AT: [f32; 3] = [0.0, 1.55, -30.0];
const FOV_Y_DEGREES: f32 = 50.0;
const SWAY: f32 = 0.35;
const NEAR: f32 = 0.05;
const FAR: f32 = 200.0;

/// The moon: straight ahead and low, so its path runs to the viewer, and drawn
/// larger than life, as every painting of one is.
const MOON_ELEVATION_DEGREES: f32 = 12.0;
const MOON_RADIUS: f32 = 0.05;

/// The water grid.
const COLUMNS: usize = 200;
const ROWS: usize = 220;

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct SceneUniform {
    view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    forward: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    moon: [f32; 4],
    /// `[hue, onset envelope, treble, beat swell]`.
    light: [f32; 4],
    /// `[srgb_target, columns, rows, largest crest]`.
    grid: [f32; 4],
    waves: [[f32; 4]; WAVES],
    phases: [[f32; 4]; WAVES / 4],
}

/// One wave train's fixed shape: its direction of travel, wavenumber,
/// full-level amplitude and angular speed.
#[derive(Copy, Clone, Debug)]
struct Train {
    direction: [f32; 2],
    k: f32,
    amplitude: f32,
    omega: f32,
    listens_to_hz: f32,
}

fn trains() -> [Train; WAVES] {
    std::array::from_fn(|i| {
        let t = i as f32 / (WAVES - 1) as f32;
        let wavelength = LONGEST * (SHORTEST / LONGEST).powf(t);
        let k = std::f32::consts::TAU / wavelength;
        // Spread about "towards the viewer" (+z), alternating sides and
        // widening for the shorter trains, so the chop crosses the swell.
        let side = if i % 2 == 0 { 1.0 } else { -1.0 };
        // A small fixed jitter so no two trains share a heading. Bounded: an
        // earlier jitter grew with the index and sent the eleventh train
        // almost sideways, which the unit test below caught.
        let angle = side * (0.12 + 0.7 * t) + 0.04 * (i % 3) as f32;
        Train {
            direction: [angle.sin(), angle.cos()],
            k,
            amplitude: STEEPNESS / k,
            omega: (GRAVITY * k).sqrt() * TIME_SCALE,
            listens_to_hz: LOW_HZ * (HIGH_HZ / LOW_HZ).powf(t),
        }
    })
}

/// The tallest crest the sea can ever make: every train at full level, lifted
/// by a full beat, in phase.
fn largest_crest() -> f32 {
    trains().iter().map(|t| t.amplitude).sum::<f32>() * (1.0 + BEAT_LIFT)
}

/// Each train's band level, 0..1 on the shared display scale, or `None` with
/// no spectrum.
fn band_levels(frame: &VisualFrame) -> Option<[f32; WAVES]> {
    if frame.levels.len() < 2 || frame.band_centres.len() != frame.levels.len() {
        return None;
    }
    let offset = gain_db(frame.gain);
    let trains = trains();
    Some(std::array::from_fn(|i| {
        match frame.band_position(trains[i].listens_to_hz) {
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

fn follow(current: f32, target: f32, seconds: f32) -> f32 {
    let rate = if target > current {
        ATTACK_RATE
    } else {
        RELEASE_RATE
    };
    current + (target - current) * (1.0 - (-rate * seconds.max(0.0)).exp())
}

fn beat_swell(musical: &Musical) -> f32 {
    if musical.bpm <= 0.0 {
        return 0.0;
    }
    let swell = ((std::f32::consts::TAU * musical.beat_phase).cos() + 1.0) * 0.5;
    musical.beat_confidence.clamp(0.0, 1.0) * swell
}

fn moon_direction() -> [f32; 3] {
    let e = MOON_ELEVATION_DEGREES.to_radians();
    [0.0, e.sin(), -e.cos()]
}

fn eye_at(seconds: f32) -> [f32; 3] {
    [SWAY * (seconds * 0.07).sin(), EYE_HEIGHT, 0.0]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalised(v: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    [v[0] / length, v[1] / length, v[2] / length]
}

fn grid_indices() -> Vec<u32> {
    let mut indices = Vec::with_capacity((ROWS - 1) * (COLUMNS - 1) * 6);
    for row in 0..ROWS - 1 {
        for column in 0..COLUMNS - 1 {
            let a = (row * COLUMNS + column) as u32;
            let b = a + COLUMNS as u32;
            indices.extend_from_slice(&[a, a + 1, b + 1, a, b + 1, b]);
        }
    }
    indices
}

pub struct MoonlitOcean {
    sky_pipeline: wgpu::RenderPipeline,
    water_pipeline: wgpu::RenderPipeline,
    scene_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    index_buffer: wgpu::Buffer,
    msaa_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    trains: [Train; WAVES],
    /// Each train's followed level and its phase, wrapped to one turn.
    levels: [f32; WAVES],
    phases: [f32; WAVES],
    measured: bool,
    seconds: f32,
    treble: f32,
    energy: f32,
    width: u32,
    height: u32,
    srgb: f32,
}

impl MoonlitOcean {
    pub(crate) fn new(gpu: &Gpu, width: u32, height: u32) -> Self {
        let Gpu { device, format, .. } = *gpu;
        let srgb = target_is_srgb(format);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("moonlit-ocean-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_source(include_str!("moonlit_ocean.wgsl"))),
        });
        let scene_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("moonlit-ocean-scene"),
            size: std::mem::size_of::<SceneUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("moonlit-ocean-layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("moonlit-ocean-bind-group"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: scene_buffer.as_entire_binding(),
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("moonlit-ocean-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |label: &str, vs: &str, fs: &str, write_depth: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(write_depth),
                    depth_compare: Some(if write_depth {
                        wgpu::CompareFunction::Less
                    } else {
                        wgpu::CompareFunction::Always
                    }),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: SAMPLE_COUNT,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let sky_pipeline = pipeline("moonlit-ocean-sky", "vs_sky", "fs_sky", false);
        let water_pipeline = pipeline("moonlit-ocean-water", "vs_water", "fs_water", true);
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("moonlit-ocean-indices"),
            contents: bytemuck::cast_slice(&grid_indices()),
            usage: wgpu::BufferUsages::INDEX,
        });
        let (msaa_view, depth_view) = targets(device, format, width, height);

        Self {
            sky_pipeline,
            water_pipeline,
            scene_buffer,
            bind_group,
            index_buffer,
            msaa_view,
            depth_view,
            trains: trains(),
            levels: [0.0; WAVES],
            phases: [0.0; WAVES],
            measured: false,
            seconds: 0.0,
            treble: 0.0,
            energy: 0.0,
            width: width.max(1),
            height: height.max(1),
            srgb,
        }
    }

    fn advance(&mut self, measured: &[f32; WAVES], musical: &Musical, seconds: f32) {
        let seconds = seconds.max(0.0);
        for (level, target) in self.levels.iter_mut().zip(measured) {
            *level = follow(*level, *target, seconds);
        }
        let treble = measured[WAVES - 4..].iter().sum::<f32>() / 4.0;
        self.treble = follow(self.treble, treble, seconds);
        self.energy = (self.energy - ONSET_DECAY * seconds).max(musical.onset.clamp(0.0, 1.0));
        let loudness = self.levels.iter().sum::<f32>() / WAVES as f32;
        let pace = 0.85 + 0.4 * loudness;
        for (phase, train) in self.phases.iter_mut().zip(&self.trains) {
            *phase = (*phase + train.omega * seconds * pace).rem_euclid(std::f32::consts::TAU);
        }
        self.seconds += seconds;
        self.measured = true;
    }

    fn uniform(&self, musical: &Musical) -> SceneUniform {
        let aspect = self.width as f32 / self.height.max(1) as f32;
        let tan_half = (FOV_Y_DEGREES.to_radians() * 0.5).tan() / aspect.min(1.0);
        let eye = eye_at(self.seconds);
        let target = [eye[0] * 0.3, LOOK_AT[1], LOOK_AT[2]];
        let projection = camera::perspective(2.0 * tan_half.atan(), aspect, NEAR, FAR);
        let view_proj = projection.mul(&camera::look_at(eye, target, [0.0, 1.0, 0.0]));
        let forward = normalised([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
        let right = normalised(cross(forward, [0.0, 1.0, 0.0]));
        let up = cross(right, forward);
        let radians_per_pixel = 2.0 * tan_half / self.height.max(1) as f32;
        let swell = beat_swell(musical);
        let lift = 1.0 + BEAT_LIFT * swell;
        let moon = moon_direction();
        SceneUniform {
            view_proj: view_proj.as_array(),
            eye: [eye[0], eye[1], eye[2], self.seconds],
            forward: [forward[0], forward[1], forward[2], tan_half],
            right: [right[0], right[1], right[2], aspect],
            up: [up[0], up[1], up[2], radians_per_pixel],
            moon: [moon[0], moon[1], moon[2], MOON_RADIUS],
            light: [
                hue_for_centroid(musical.centroid_hz),
                self.energy,
                self.treble,
                swell,
            ],
            grid: [self.srgb, COLUMNS as f32, ROWS as f32, largest_crest()],
            waves: std::array::from_fn(|i| {
                let t = &self.trains[i];
                let level = CALM + (1.0 - CALM) * self.levels[i];
                [
                    t.direction[0],
                    t.direction[1],
                    t.k,
                    t.amplitude * level * lift,
                ]
            }),
            phases: std::array::from_fn(|v| std::array::from_fn(|j| self.phases[v * 4 + j])),
        }
    }
}

impl Visual for MoonlitOcean {
    fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) {
        if width == 0 || height == 0 || (width == self.width && height == self.height) {
            return;
        }
        self.width = width;
        self.height = height;
        let (msaa_view, depth_view) = targets(gpu.device, gpu.format, width, height);
        self.msaa_view = msaa_view;
        self.depth_view = depth_view;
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
        if let Some(levels) = band_levels(frame) {
            self.advance(&levels, &frame.musical, frame.elapsed_seconds);
        }
        if self.measured {
            queue.write_buffer(
                &self.scene_buffer,
                0,
                bytemuck::bytes_of(&self.uniform(&frame.musical)),
            );
        }

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("moonlit-ocean-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("moonlit-ocean-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.msaa_view,
                    resolve_target: Some(target),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(background(format)),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // Nothing measured is nothing drawn.
            if self.measured {
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_pipeline(&self.sky_pipeline);
                pass.draw(0..3, 0..1);
                pass.set_pipeline(&self.water_pipeline);
                pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..((ROWS - 1) * (COLUMNS - 1) * 6) as u32, 0, 0..1);
            }
        }
        encoder.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sea_can_never_reach_the_eye() {
        let crest = largest_crest();
        assert!(
            crest < EYE_HEIGHT * 0.6,
            "a crest of {crest} under an eye at {EYE_HEIGHT}"
        );
    }

    #[test]
    fn the_trains_run_from_swell_to_chop_with_deep_water_speeds() {
        let trains = trains();
        for pair in trains.windows(2) {
            assert!(pair[0].k < pair[1].k, "shorter waves come later");
            assert!(pair[0].listens_to_hz < pair[1].listens_to_hz);
            assert!(pair[0].omega < pair[1].omega, "a short wave turns faster");
            // Phase speed omega / k falls with wavelength, as in deep water.
            assert!(pair[0].omega / pair[0].k > pair[1].omega / pair[1].k);
        }
        // Every train travels broadly towards the viewer.
        assert!(trains.iter().all(|t| t.direction[1] > 0.3));
    }

    #[test]
    fn the_bands_are_read_where_their_frequencies_are() {
        let centres: Vec<f32> = (0..64)
            .map(|i| 20.0 * 1000f32.powf(i as f32 / 63.0))
            .collect();
        let levels: Vec<f32> = centres
            .iter()
            .map(|hz| if *hz < 120.0 { 0.0 } else { -72.0 })
            .collect();
        let frame = VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0).with_spectrum(&levels, &centres);
        let bands = band_levels(&frame).expect("a spectrum");
        assert!(bands[0] > 0.9, "the swell hears the bass: {}", bands[0]);
        assert!(
            bands[WAVES - 1] < 0.01,
            "the chop does not: {}",
            bands[WAVES - 1]
        );
        assert!(band_levels(&VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0)).is_none());
    }

    #[test]
    fn the_moon_is_ahead_and_above_the_horizon() {
        let moon = moon_direction();
        assert!(moon[1] > 0.1 && moon[2] < -0.9);
    }
}
