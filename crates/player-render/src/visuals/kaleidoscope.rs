//! Kaleidoscope: an endless folded lattice, flown through (2026-12-01).
//!
//! The gallery's first *abstract* visual. Every other entry is a display of
//! something -- a stereo field, a spectrum, a waveform -- with a picture made of
//! it; this one is a picture first, and the music is what moves it. It keeps the
//! gallery's rules anyway, because they are what keep a visual honest:
//!
//! - **It computes no DSP** (decision 2). The analyser's bands are summarised
//!   into three levels -- bass, mids, treble -- over [`scale`]'s own display
//!   window, which is a reading of a display rather than a measurement.
//! - **Nothing measured is nothing drawn**, and every clock here (the flight,
//!   the drift of the folds) stops when the feed does, so a paused track holds
//!   its picture.
//! - **Everything moves in seconds**, never per frame: the flight is integrated
//!   from `elapsed_seconds` and every smoothing constant is a rate, so the
//!   desktop's 60Hz and a browser's 144Hz draw the same journey.
//! - **The onset is idempotent** (decision 43): it enters an envelope through
//!   `max` and leaves on a clock, so a fast display that reads the same onset
//!   three times flares exactly once.
//!
//! What the music does, in the order a listener notices:
//!
//! - **Bass spreads the lattice.** The folds' offset grows with it, so a kick
//!   pushes every crystal outwards at once.
//! - **The mids turn the folds.** The two fold angles swing slowly on their
//!   own and lean further with the mids, which is what makes the structure
//!   morph rather than merely pulse -- always inside the range where the fold
//!   makes a structure at all (see [`SAFE_ANGLES`]).
//! - **The treble lights the veins** along the crystal's edges.
//! - **Onsets flare the glow** the lattice gives off, and **the beat** -- only a
//!   believed one, scaled by its confidence (decision 45) -- breathes the light
//!   and rolls the camera gently.
//! - **Loudness is speed.** The flight never stops while music plays, but a
//!   loud passage travels faster than a quiet one.
//! - **The brightness is the colour**, through [`palette`], so 3kHz is the same
//!   colour here as on the particle field and the solid.
//!
//! The march renders into a texture of its own and upscales, decision 47's
//! arrangement from the raymarched solid -- see [`MAX_MARCH_PIXELS`] for this
//! visual's own budget, which is lower because its distance field is several
//! times the work.

use crate::attachments::{background, shader_source, target_is_srgb, BACKGROUND};
use crate::visual::{Gpu, Musical, Visual, VisualFrame};

use super::palette::hue_for_centroid;
use super::scale;

/// The three ranges the bands are summarised into, in Hz.
const BASS_TOP_HZ: f32 = 200.0;
const MID_TOP_HZ: f32 = 2_500.0;

/// How fast the summarised levels follow the music, per second: quick to rise
/// so a kick lands on the kick, slower to fall so the structure eases back
/// rather than snapping.
const ATTACK_RATE: f32 = 22.0;
const RELEASE_RATE: f32 = 4.0;

/// The onset envelope's fall, per second (decision 43's rule).
const ONSET_DECAY: f32 = 2.8;

/// The flight, in world units per second: always moving while music plays,
/// faster when it is loud. The tunnel's confirmed 3.6 units a second is the
/// ceiling this stays under -- that was settled by a person for comfort, and a
/// lattice passing close to the eye reads as faster than a tube wall does.
const CRUISE_SPEED: f32 = 0.55;
const LOUD_SPEED: f32 = 1.6;

/// The corridor's centre line: `x = X_AMP sin(z X_RATE)`, `y = Y_AMP cos(z
/// Y_RATE)`. A gentle weave, a couple of cell widths per cycle, so the lattice
/// slides past at an angle instead of being approached head-on forever.
const PATH_X_AMP: f32 = 0.9;
const PATH_X_RATE: f32 = 0.11;
const PATH_Y_AMP: f32 = 0.55;
const PATH_Y_RATE: f32 = 0.083;

/// The empty space around the path, and the size of a lattice cell.
const CORRIDOR: f32 = 0.75;
const CELL: f32 = 4.6;

/// How far ahead along the path the camera looks.
const LOOK_AHEAD: f32 = 2.5;

/// The fold geometry at rest and how far each band moves it.
const OFFSET_REST: f32 = 0.95;
const OFFSET_BASS: f32 = 0.22;
const THICKNESS_REST: f32 = 0.16;
const THICKNESS_BASS: f32 = 0.08;

/// The two fold angles, in radians: each swings slowly about a centre and the
/// mids lean it further, and **nothing lets either leave [`SAFE_ANGLES`]**.
///
/// They used to drift linearly forever, which was a bug reported live
/// (2026-12-02): about fifteen seconds in, the first angle passed 0.6 and the
/// folds stopped making a bounded crystal and filled space, so every ray saw
/// the same glow and the frame went to one flat colour that only flashed.
/// Swings are periodic and bounded, so the structure keeps morphing without
/// ever wandering out of the shapes the fold can make.
const ANGLE_CENTRE: [f32; 2] = [0.15, 0.10];
const ANGLE_SWING: [f32; 2] = [0.28, 0.25];
const ANGLE_RATE: [f32; 2] = [0.05, 0.037];
const ANGLE_PHASE: [f32; 2] = [0.0, 1.0];
const ANGLE_MID: [f32; 2] = [0.15, 0.12];

/// Where the fold makes a structure at all, `[low, high]` per angle. Measured
/// rather than derived (2026-12-02): a sweep of both angles at 320x180
/// measuring the picture's brightness spread, which is 40-60 inside this box
/// and falls to nearly zero -- a flat frame -- outside it, steeply past 0.6 on
/// the first angle and 0.5 on the second.
const SAFE_ANGLES: [[f32; 2]; 2] = [[-0.3, 0.6], [-0.3, 0.5]];

/// The fold angles as designed: the swing plus the mids' lean.
fn swung_angles(seconds: f32, mid: f32) -> [f32; 2] {
    std::array::from_fn(|i| {
        ANGLE_CENTRE[i]
            + ANGLE_SWING[i] * (seconds * ANGLE_RATE[i] + ANGLE_PHASE[i]).sin()
            + ANGLE_MID[i] * mid.clamp(0.0, 1.0)
    })
}

/// The fold angles the shader is given: the design, clamped to
/// [`SAFE_ANGLES`] as a backstop. The design never reaches the clamp (a unit
/// test holds it to that, so the clamp never flattens the motion); the clamp
/// is there so a later retune cannot bring the flat frame back.
fn fold_angles(seconds: f32, mid: f32) -> [f32; 2] {
    let swung = swung_angles(seconds, mid);
    std::array::from_fn(|i| swung[i].clamp(SAFE_ANGLES[i][0], SAFE_ANGLES[i][1]))
}

/// How much the camera rolls, slowly on its own and with a believed beat.
const ROLL_DRIFT: f32 = 0.05;
const ROLL_BEAT: f32 = 0.05;

/// The vertical half field of view's tangent for a landscape window. Wide, as
/// the tunnel's is, because the scene surrounds the eye.
const TAN_HALF_FOV: f32 = 0.78;

/// The glow at rest and at a full onset.
const GLOW_REST: f32 = 0.5;
const GLOW_ONSET: f32 = 2.4;

/// The most fragments the march may cost. The raymarched solid measured its
/// own march at under a millisecond at 4K and capped at 8.3M pixels; this
/// distance field folds five times per step and runs more steps through a
/// scene that has no outside, so the cap is a 1440p frame. Above it the march
/// renders smaller and is filtered up, which a lattice dissolving into fog
/// hides far better than a hard silhouette would.
///
/// Measured 2026-12-01 against the vectorscope at the same sizes (readback
/// cancels out): 3.72ms against 2.31 at 1080p, 6.52 against 4.33 at 1440p --
/// so the march itself is about 1.4ms and 2.2ms on this machine's discrete GPU.
/// The raymarched solid measured 2.89 and 5.10 in the same run.
const MAX_MARCH_PIXELS: f32 = 3_700_000.0;

const MARCH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct SceneUniform {
    eye: [f32; 4],
    forward: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    /// `[tan_half_fov, aspect, srgb_target, seconds]`.
    view: [f32; 4],
    /// `[x amplitude, x rate, y amplitude, y rate]`.
    path: [f32; 4],
    /// `[angle 1, angle 2, offset, thickness]`.
    fold: [f32; 4],
    /// `[hue, glow, veins, has_spectrum]`.
    light: [f32; 4],
    /// `[corridor, cell, fog, beat swell]`.
    space: [f32; 4],
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct PresentUniform {
    /// `[srgb_target, background r, g, b]`.
    settings: [f32; 4],
}

/// The three summarised levels, each 0..1 over the display window.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
struct Bands {
    bass: f32,
    mid: f32,
    treble: f32,
}

impl Bands {
    fn loudness(self) -> f32 {
        (self.bass * 0.5 + self.mid * 0.35 + self.treble * 0.15).clamp(0.0, 1.0)
    }
}

/// Summarises the frame's own bands into bass, mids and treble.
///
/// `None` when there is no spectrum, which draws nothing. Each range is the
/// mean of its bands' heights on [`scale`]'s display -- the same -72..0 dBFS
/// window and the same meaning of gain the bars and the waterfall use -- so the
/// lattice and the bars agree about what "loud bass" is.
fn summarise(frame: &VisualFrame) -> Option<Bands> {
    if frame.levels.len() < 2 || frame.band_centres.len() != frame.levels.len() {
        return None;
    }
    let gain_db = scale::gain_db(frame.gain);
    let mut sums = [0.0f32; 3];
    let mut counts = [0u32; 3];
    for (level, hz) in frame.levels.iter().zip(frame.band_centres) {
        let range = if *hz < BASS_TOP_HZ {
            0
        } else if *hz < MID_TOP_HZ {
            1
        } else {
            2
        };
        sums[range] += scale::normalise(*level, gain_db);
        counts[range] += 1;
    }
    let mean = |i: usize| {
        if counts[i] == 0 {
            0.0
        } else {
            sums[i] / counts[i] as f32
        }
    };
    Some(Bands {
        bass: mean(0),
        mid: mean(1),
        treble: mean(2),
    })
}

/// One step of an attack/release follower, timed in seconds.
fn follow(current: f32, target: f32, seconds: f32) -> f32 {
    let rate = if target > current {
        ATTACK_RATE
    } else {
        RELEASE_RATE
    };
    current + (target - current) * (1.0 - (-rate * seconds.max(0.0)).exp())
}

/// The corridor's centre at depth `z`. The shader's `path_at` is the same
/// function; the camera rides this one.
fn path_at(z: f32) -> [f32; 2] {
    [
        PATH_X_AMP * (z * PATH_X_RATE).sin(),
        PATH_Y_AMP * (z * PATH_Y_RATE).cos(),
    ]
}

/// Where the eye is after flying `travel` units.
fn eye_at(travel: f32) -> [f32; 3] {
    let z = -travel;
    let [x, y] = path_at(z);
    [x, y, z]
}

/// How much a believed beat swells the light, 0..1: highest on the beat and
/// continuous across it, scaled by confidence (decision 45) and zero without a
/// tempo.
fn beat_swell(musical: &Musical) -> f32 {
    if musical.bpm <= 0.0 {
        return 0.0;
    }
    let swell = ((std::f32::consts::TAU * musical.beat_phase).cos() + 1.0) * 0.5;
    musical.beat_confidence.clamp(0.0, 1.0) * swell
}

fn march_size(width: u32, height: u32) -> (u32, u32) {
    let (width, height) = (width.max(1), height.max(1));
    let pixels = width as f32 * height as f32;
    if pixels <= MAX_MARCH_PIXELS {
        return (width, height);
    }
    let scale = (MAX_MARCH_PIXELS / pixels).sqrt();
    (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    )
}

fn march_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let (width, height) = march_size(width, height);
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("kaleidoscope-march"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: MARCH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

pub struct Kaleidoscope {
    march_pipeline: wgpu::RenderPipeline,
    upscale_pipeline: wgpu::RenderPipeline,
    scene_buffer: wgpu::Buffer,
    present_buffer: wgpu::Buffer,
    upscale_layout: wgpu::BindGroupLayout,
    march_bind_group: wgpu::BindGroup,
    upscale_bind_group: wgpu::BindGroup,
    march_view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    /// The followed levels, the onset envelope, and the two clocks: seconds of
    /// music played and distance flown. All of it stops with the feed.
    bands: Bands,
    energy: f32,
    seconds: f32,
    travel: f32,
    width: u32,
    height: u32,
    srgb: f32,
}

impl Kaleidoscope {
    pub(crate) fn new(gpu: &Gpu, width: u32, height: u32) -> Self {
        let Gpu { device, format, .. } = *gpu;
        let srgb = target_is_srgb(format);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("kaleidoscope-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_source(include_str!("kaleidoscope.wgsl"))),
        });

        let scene_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kaleidoscope-scene"),
            size: std::mem::size_of::<SceneUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let present_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kaleidoscope-present"),
            size: std::mem::size_of::<PresentUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kaleidoscope-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let uniform_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let march_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kaleidoscope-march-layout"),
            entries: &[uniform_entry(0)],
        });
        let upscale_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kaleidoscope-upscale-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                uniform_entry(4),
            ],
        });
        let march_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("kaleidoscope-march-bind-group"),
            layout: &march_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: scene_buffer.as_entire_binding(),
            }],
        });

        let pipeline = |label: &str,
                        layout: &wgpu::BindGroupLayout,
                        entry: &str,
                        target: wgpu::TextureFormat| {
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
                        format: target,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                // Decision 47: the edges come out of the distance field.
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let march_pipeline = pipeline(
            "kaleidoscope-march-pipeline",
            &march_layout,
            "fs_march",
            MARCH_FORMAT,
        );
        let upscale_pipeline = pipeline(
            "kaleidoscope-upscale-pipeline",
            &upscale_layout,
            "fs_upscale",
            format,
        );

        let march_view = march_view(device, width, height);
        let upscale_bind_group = upscale_group(
            device,
            &upscale_layout,
            &march_view,
            &sampler,
            &present_buffer,
        );

        Self {
            march_pipeline,
            upscale_pipeline,
            scene_buffer,
            present_buffer,
            upscale_layout,
            march_bind_group,
            upscale_bind_group,
            march_view,
            sampler,
            bands: Bands::default(),
            energy: 0.0,
            seconds: 0.0,
            travel: 0.0,
            width: width.max(1),
            height: height.max(1),
            srgb,
        }
    }

    /// Advances the followers and the clocks by one frame of music.
    fn advance(&mut self, measured: Bands, musical: &Musical, seconds: f32) {
        let seconds = seconds.max(0.0);
        self.bands = Bands {
            bass: follow(self.bands.bass, measured.bass, seconds),
            mid: follow(self.bands.mid, measured.mid, seconds),
            treble: follow(self.bands.treble, measured.treble, seconds),
        };
        let onset = musical.onset.clamp(0.0, 1.0);
        self.energy = (self.energy - ONSET_DECAY * seconds).max(onset);
        self.seconds += seconds;
        self.travel += seconds * (CRUISE_SPEED + LOUD_SPEED * self.bands.loudness());
    }

    fn uniform(&self, musical: &Musical, has_spectrum: bool) -> SceneUniform {
        let aspect = self.width as f32 / self.height.max(1) as f32;
        let eye = eye_at(self.travel);
        let ahead = eye_at(self.travel + LOOK_AHEAD);
        let forward = normalise([ahead[0] - eye[0], ahead[1] - eye[1], ahead[2] - eye[2]]);
        let swell = beat_swell(musical);
        let roll = ROLL_DRIFT * (self.seconds * 0.13).sin()
            + ROLL_BEAT * swell * (self.seconds * 0.5).sin().signum();
        let world_up = [roll.sin(), roll.cos(), 0.0];
        let right = normalise(cross(forward, world_up));
        let up = cross(right, forward);
        // A tall window is bound horizontally, so the tangent is widened there
        // rather than letting the sides shrink to a slit.
        let tan_half = TAN_HALF_FOV / aspect.min(1.0);
        let b = self.bands;
        let angles = fold_angles(self.seconds, b.mid);
        SceneUniform {
            eye: [eye[0], eye[1], eye[2], 0.0],
            forward: [forward[0], forward[1], forward[2], 0.0],
            right: [right[0], right[1], right[2], 0.0],
            up: [up[0], up[1], up[2], 0.0],
            view: [tan_half, aspect, self.srgb, self.seconds],
            path: [PATH_X_AMP, PATH_X_RATE, PATH_Y_AMP, PATH_Y_RATE],
            fold: [
                angles[0],
                angles[1],
                OFFSET_REST + OFFSET_BASS * b.bass,
                THICKNESS_REST + THICKNESS_BASS * b.bass,
            ],
            light: [
                hue_for_centroid(musical.centroid_hz),
                GLOW_REST + GLOW_ONSET * self.energy,
                b.treble * b.treble * 1.6,
                if has_spectrum { 1.0 } else { 0.0 },
            ],
            space: [CORRIDOR, CELL, 0.11, swell],
        }
    }
}

fn upscale_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    marched: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    present: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("kaleidoscope-upscale-bind-group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(marched),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: present.as_entire_binding(),
            },
        ],
    })
}

impl Visual for Kaleidoscope {
    fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) {
        if width == 0 || height == 0 || (width == self.width && height == self.height) {
            return;
        }
        self.width = width;
        self.height = height;
        self.march_view = march_view(gpu.device, width, height);
        self.upscale_bind_group = upscale_group(
            gpu.device,
            &self.upscale_layout,
            &self.march_view,
            &self.sampler,
            &self.present_buffer,
        );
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

        let measured = summarise(frame);
        if let Some(bands) = measured {
            self.advance(bands, &frame.musical, frame.elapsed_seconds);
        }
        queue.write_buffer(
            &self.scene_buffer,
            0,
            bytemuck::bytes_of(&self.uniform(&frame.musical, measured.is_some())),
        );
        let [r, g, b] = BACKGROUND;
        queue.write_buffer(
            &self.present_buffer,
            0,
            bytemuck::bytes_of(&PresentUniform {
                settings: [self.srgb, r as f32, g as f32, b as f32],
            }),
        );

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("kaleidoscope-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("kaleidoscope-march-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.march_view,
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
                label: Some("kaleidoscope-upscale-pass"),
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
            pass.set_bind_group(0, Some(&self.upscale_bind_group), &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.finish()
    }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalise(v: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    [v[0] / length, v[1] / length, v[2] / length]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_with<'a>(levels: &'a [f32], centres: &'a [f32]) -> VisualFrame<'a> {
        VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0).with_spectrum(levels, centres)
    }

    #[test]
    fn the_bands_are_read_where_their_frequencies_are() {
        let centres = [50.0, 100.0, 500.0, 1000.0, 5000.0, 10000.0];
        let bass_heavy = [0.0, 0.0, -72.0, -72.0, -72.0, -72.0];
        let bands = summarise(&frame_with(&bass_heavy, &centres)).expect("a spectrum");
        assert!((bands.bass - 1.0).abs() < 1e-4);
        assert!(bands.mid.abs() < 1e-4 && bands.treble.abs() < 1e-4);
        let bright = [-72.0, -72.0, -72.0, -72.0, 0.0, 0.0];
        let bands = summarise(&frame_with(&bright, &centres)).expect("a spectrum");
        assert!((bands.treble - 1.0).abs() < 1e-4 && bands.bass.abs() < 1e-4);
    }

    #[test]
    fn no_spectrum_is_nothing_to_draw() {
        assert_eq!(summarise(&frame_with(&[], &[])), None);
    }

    #[test]
    fn the_followers_move_in_seconds_not_frames() {
        // Sixty frames of a sixtieth land where one frame of a second does:
        // the exponential follower composes exactly, which is what keeps the
        // desktop and a 144Hz browser on the same picture.
        let mut stepped = 0.0;
        for _ in 0..60 {
            stepped = follow(stepped, 1.0, 1.0 / 60.0);
        }
        let once = follow(0.0, 1.0, 1.0);
        assert!((stepped - once).abs() < 1e-4, "{stepped} against {once}");
    }

    #[test]
    fn the_eye_rides_the_corridor_and_its_look_ahead_stays_inside_it() {
        // The eye is on the path by construction; what could leave the corridor
        // is the line from the eye to where it looks. Sampled along a long
        // flight, every point on that line stays within the corridor -- the
        // weave is a curvature budget, as the tunnel's bends were.
        for i in 0..4000 {
            let travel = i as f32 * 0.25;
            let eye = eye_at(travel);
            let ahead = eye_at(travel + LOOK_AHEAD);
            for k in 0..=10 {
                let t = k as f32 / 10.0;
                let p = [
                    eye[0] + (ahead[0] - eye[0]) * t,
                    eye[1] + (ahead[1] - eye[1]) * t,
                    eye[2] + (ahead[2] - eye[2]) * t,
                ];
                let centre = path_at(p[2]);
                let off = ((p[0] - centre[0]).powi(2) + (p[1] - centre[1]).powi(2)).sqrt();
                assert!(
                    off < CORRIDOR * 0.5,
                    "{off} off the path at travel {travel}"
                );
            }
        }
    }

    #[test]
    fn the_flight_stays_under_the_tunnels_confirmed_speed() {
        let fastest = CRUISE_SPEED + LOUD_SPEED;
        assert!(fastest < 3.6, "{fastest} units a second");
    }

    #[test]
    fn the_beat_breathes_only_when_there_is_one_to_believe() {
        let mut beat = Musical {
            bpm: 120.0,
            beat_confidence: 1.0,
            ..Musical::default()
        };
        assert!((beat_swell(&beat) - 1.0).abs() < 1e-6);
        beat.beat_confidence = 0.0;
        assert_eq!(beat_swell(&beat), 0.0);
        assert_eq!(beat_swell(&Musical::default()), 0.0);
    }

    #[test]
    fn the_fold_angles_never_leave_the_shapes_the_fold_can_make() {
        // The bug this replaces: angles that drifted without limit and, fifteen
        // seconds in, folded the lattice into a flat frame. Every moment of a
        // long listen, at no mids and at full mids, stays inside the box the
        // sweep measured.
        for step in 0..200_000 {
            let seconds = step as f32 * 0.05;
            for mid in [0.0, 0.5, 1.0] {
                let angles = swung_angles(seconds, mid);
                for (angle, [low, high]) in angles.iter().zip(SAFE_ANGLES) {
                    assert!(
                        (low..=high).contains(angle),
                        "{angle} outside {low}..{high} at {seconds}s, mids {mid}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_march_is_capped_by_area() {
        assert_eq!(march_size(1920, 1080), (1920, 1080));
        let (w, h) = march_size(3840, 2160);
        assert!((w * h) as f32 <= MAX_MARCH_PIXELS * 1.01);
        assert!(((w as f32 / h as f32) - 16.0 / 9.0).abs() < 0.01);
    }
}
