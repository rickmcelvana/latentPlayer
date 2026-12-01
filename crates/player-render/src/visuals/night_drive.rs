//! Night drive: a road at night through a landscape made of the spectrum
//! (2026-12-02). The gallery's first *scene* -- a place rather than a display
//! or a pattern -- and still a reading of the music, not a mood laid over it.
//!
//! - **The land is the spectrum's history**, kept exactly as the waterfall
//!   keeps one ([`RingHistory`], rows of dBFS read in the vertex shader) and
//!   in the waterfall's own orientation since 2026-12-01: new rows rise at the
//!   horizon and roll towards the viewer. Mirrored about the road, treble is
//!   the low hills at the verge and bass the mountains at the far edges, so a
//!   kick raises a range on both sides at once and a hi-hat ripples the
//!   roadside.
//! - **Loudness is speed.** The rows arrive on [`ROW_HZ`]'s clock scaled by a
//!   followed loudness, so a quiet passage cruises and a loud one drives --
//!   always in seconds, never per frame.
//! - **The beat** -- only a believed one, scaled by its confidence (decision
//!   45) -- swells the sun and lifts the camera a touch; **onsets** flare the
//!   neon grid (decision 43's idempotent envelope); **bass** makes the sun
//!   burn and **treble** sets the stars twinkling; **the centroid** colours the
//!   grid, through the same [`palette`] every other visual uses.
//!
//! No DSP (decision 2): the bands are resampled onto a fixed axis by the
//! frequency each belongs to, as the raymarched solid does, and that is all.
//! Nothing measured draws nothing; a feed that stops holds the scene still.

use wgpu::util::DeviceExt;

use crate::attachments::{
    background, shader_source, target_is_srgb, targets, DEPTH_FORMAT, SAMPLE_COUNT,
};
use crate::camera::{self, Mat4};
use crate::visual::{Gpu, Musical, Visual, VisualFrame};

use super::history::RingHistory;
use super::palette::hue_for_centroid;
use super::scale::{gain_db, normalise, RANGE_DB};

/// The spectrum axis the land is built on: 64 points (a 256-byte texture row)
/// from 40Hz to 16kHz, log-spaced, placed by real frequency.
const AXIS_POINTS: usize = 64;
const AXIS_LOW_HZ: f32 = 40.0;
const AXIS_HIGH_HZ: f32 = 16_000.0;

/// What an unwritten or off-axis point means: far below the display, flat land.
const SILENT_DB: f32 = -200.0;

/// Rows a second at cruising speed, how many are kept, and how far apart they
/// lie. 160 rows at 0.2 is a road 32 units long to the horizon; at 24 rows a
/// second that is about seven seconds of music between the horizon and the
/// windscreen.
const ROW_HZ: f32 = 24.0;
const ROWS: usize = 160;
const ROW_SPACING: f32 = 0.2;

/// The land across: how many grid columns, how far each side, how wide the
/// road, how tall a full-scale mountain.
const COLUMNS: usize = 161;
const HALF_WIDTH: f32 = 9.0;
const ROAD_HALF: f32 = 0.55;
const MOUNTAIN: f32 = 3.4;

/// Speed as a multiple of [`ROW_HZ`]: cruising, and how much loudness adds.
/// A loud passage drives about twice as fast as a quiet one.
const CRUISE: f32 = 0.7;
const LOUD: f32 = 0.75;

/// Followers and the onset envelope, per second.
const ATTACK_RATE: f32 = 18.0;
const RELEASE_RATE: f32 = 3.0;
const ONSET_DECAY: f32 = 3.0;

/// The camera: low over the road, a little behind the nearest row, looking a
/// touch down towards the horizon; a slow drift across the lane, and a lift on
/// a believed beat.
const EYE_HEIGHT: f32 = 0.55;
const EYE_BACK: f32 = 0.2;
const LOOK_AT: [f32; 3] = [0.0, 0.42, -20.0];
const FOV_Y_DEGREES: f32 = 52.0;
const SWAY: f32 = 0.12;
const BOB: f32 = 0.018;
const NEAR: f32 = 0.05;
const FAR: f32 = 80.0;

/// The sun's radius in clip-space height, and how much a beat swells it.
const SUN_RADIUS: f32 = 0.34;
const SUN_SWELL: f32 = 0.07;

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct SceneUniform {
    view_proj: [[f32; 4]; 4],
    /// `[eye x, y, z, seconds]`.
    eye: [f32; 4],
    /// `[half width, road half width, row spacing, mountain height]`.
    dims: [f32; 4],
    /// `[srgb_target, columns, rows, head]`.
    grid: [f32; 4],
    /// `[fraction, travelled rows (wrapped), axis points, gain_db]`.
    motion: [f32; 4],
    /// `[hue, onset envelope, treble, bass]`.
    light: [f32; 4],
    /// `[sun x, sun y, sun radius, aspect]`.
    sun: [f32; 4],
    /// `[beat swell, range_db, 0, horizon y]`.
    sky: [f32; 4],
}

/// How often the along-the-road count wraps. A multiple of every period the
/// shader paints with it (dashes every 6 rows, grid every 2), so the wrap is
/// invisible; small enough that `f32` keeps it exact.
const ALONG_WRAP: u64 = 600;

fn axis_frequencies() -> [f32; AXIS_POINTS] {
    let ratio = (AXIS_HIGH_HZ / AXIS_LOW_HZ).ln();
    std::array::from_fn(|point| {
        AXIS_LOW_HZ * (point as f32 / (AXIS_POINTS - 1) as f32 * ratio).exp()
    })
}

/// The frame's own bands as dBFS on this visual's axis, or `None` with no
/// spectrum to read.
fn resample(frame: &VisualFrame) -> Option<[f32; AXIS_POINTS]> {
    if frame.levels.len() < 2 || frame.band_centres.len() != frame.levels.len() {
        return None;
    }
    let frequencies = axis_frequencies();
    Some(std::array::from_fn(|point| {
        match frame.band_position(frequencies[point]) {
            Some(position) => {
                let low = position.floor() as usize;
                let high = (low + 1).min(frame.levels.len() - 1);
                let fraction = position - low as f32;
                frame.levels[low] * (1.0 - fraction) + frame.levels[high] * fraction
            }
            None => SILENT_DB,
        }
    }))
}

/// Bass, treble and overall loudness of a resampled row, each 0..1 on the
/// shared display scale.
fn summarise(row: &[f32; AXIS_POINTS], gain: f32) -> (f32, f32, f32) {
    let offset = gain_db(gain);
    let frequencies = axis_frequencies();
    let (mut bass, mut nb, mut treble, mut nt, mut all) = (0.0, 0, 0.0, 0, 0.0);
    for (db, hz) in row.iter().zip(frequencies) {
        let level = normalise(*db, offset);
        all += level;
        if hz < 200.0 {
            bass += level;
            nb += 1;
        } else if hz > 2_500.0 {
            treble += level;
            nt += 1;
        }
    }
    (
        bass / nb.max(1) as f32,
        treble / nt.max(1) as f32,
        all / AXIS_POINTS as f32,
    )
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

/// The far edge of the land, in world space: where the sun sits.
fn horizon_point() -> [f32; 3] {
    [0.0, 0.0, -((ROWS - 1) as f32) * ROW_SPACING]
}

fn eye_at(seconds: f32, swell: f32) -> [f32; 3] {
    [
        SWAY * (seconds * 0.21).sin(),
        EYE_HEIGHT + BOB * swell,
        EYE_BACK,
    ]
}

fn view_projection(eye: [f32; 3], aspect: f32) -> Mat4 {
    // A tall window keeps the horizontal view rather than becoming a slit.
    let tan_half = (FOV_Y_DEGREES.to_radians() * 0.5).tan() / aspect.min(1.0);
    let projection = camera::perspective(2.0 * tan_half.atan(), aspect, NEAR, FAR);
    let target = [eye[0] * 0.5, LOOK_AT[1], LOOK_AT[2]];
    projection.mul(&camera::look_at(eye, target, [0.0, 1.0, 0.0]))
}

fn grid_indices() -> Vec<u32> {
    let mut indices = Vec::with_capacity((ROWS - 1) * (COLUMNS - 1) * 6);
    for age in 0..ROWS - 1 {
        for column in 0..COLUMNS - 1 {
            let a = (age * COLUMNS + column) as u32;
            let b = a + COLUMNS as u32;
            indices.extend_from_slice(&[a, a + 1, b + 1, a, b + 1, b]);
        }
    }
    indices
}

pub struct NightDrive {
    sky_pipeline: wgpu::RenderPipeline,
    land_pipeline: wgpu::RenderPipeline,
    scene_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    index_buffer: wgpu::Buffer,
    history: RingHistory,
    msaa_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    /// Rows driven since the scene was built, for the road's dashes and the
    /// grid's cross lines.
    travelled: u64,
    seconds: f32,
    bass: f32,
    treble: f32,
    loudness: f32,
    energy: f32,
    width: u32,
    height: u32,
    srgb: f32,
}

impl NightDrive {
    pub(crate) fn new(gpu: &Gpu, width: u32, height: u32) -> Self {
        let Gpu {
            device,
            queue,
            format,
        } = *gpu;
        let srgb = target_is_srgb(format);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("night-drive-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_source(include_str!("night_drive.wgsl"))),
        });
        let scene_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("night-drive-scene"),
            size: std::mem::size_of::<SceneUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut history = RingHistory::new(
            device,
            "night-drive-history",
            wgpu::TextureFormat::R32Float,
            AXIS_POINTS,
            ROWS,
            ROW_HZ,
            SILENT_DB,
        );
        history.clear(queue);

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("night-drive-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("night-drive-bind-group"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scene_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(history.view()),
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("night-drive-pipeline-layout"),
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
        let sky_pipeline = pipeline("night-drive-sky", "vs_sky", "fs_sky", false);
        let land_pipeline = pipeline("night-drive-land", "vs_land", "fs_land", true);
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("night-drive-indices"),
            contents: bytemuck::cast_slice(&grid_indices()),
            usage: wgpu::BufferUsages::INDEX,
        });
        let (msaa_view, depth_view) = targets(device, format, width, height);

        Self {
            sky_pipeline,
            land_pipeline,
            scene_buffer,
            bind_group,
            index_buffer,
            history,
            msaa_view,
            depth_view,
            travelled: 0,
            seconds: 0.0,
            bass: 0.0,
            treble: 0.0,
            loudness: 0.0,
            energy: 0.0,
            width: width.max(1),
            height: height.max(1),
            srgb,
        }
    }

    /// Drives on by one frame of music.
    fn advance(&mut self, queue: &wgpu::Queue, frame: &VisualFrame, row: &[f32; AXIS_POINTS]) {
        let seconds = frame.elapsed_seconds.max(0.0);
        let (bass, treble, loudness) = summarise(row, frame.gain);
        self.bass = follow(self.bass, bass, seconds);
        self.treble = follow(self.treble, treble, seconds);
        self.loudness = follow(self.loudness, loudness, seconds);
        self.energy =
            (self.energy - ONSET_DECAY * seconds).max(frame.musical.onset.clamp(0.0, 1.0));
        self.seconds += seconds;

        if self.history.filled() == 0 {
            // The first measurement lays the whole road at once: a scene that
            // had to wait seven seconds for its foreground would look broken.
            self.history.fill(queue, row);
            return;
        }
        let speed = CRUISE + LOUD * self.loudness;
        for _ in 0..self.history.rows_due(seconds * speed) {
            self.history.push(queue, row);
            self.travelled += 1;
        }
    }

    fn uniform(&self, musical: &Musical, gain: f32) -> SceneUniform {
        let aspect = self.width as f32 / self.height.max(1) as f32;
        let swell = beat_swell(musical);
        let eye = eye_at(self.seconds, swell);
        let view_proj = view_projection(eye, aspect);
        let sun = view_proj.project(horizon_point());
        // Clip-space height is the window's height, so a tall window would
        // draw a sun wider than itself; the radius follows the narrower axis.
        let sun_radius = SUN_RADIUS * aspect.min(1.0);
        SceneUniform {
            view_proj: view_proj.as_array(),
            eye: [eye[0], eye[1], eye[2], self.seconds],
            dims: [HALF_WIDTH, ROAD_HALF, ROW_SPACING, MOUNTAIN],
            grid: [
                self.srgb,
                COLUMNS as f32,
                ROWS as f32,
                self.history.head() as f32,
            ],
            motion: [
                self.history.fraction(),
                (self.travelled % ALONG_WRAP) as f32,
                AXIS_POINTS as f32,
                gain_db(gain),
            ],
            light: [
                hue_for_centroid(musical.centroid_hz),
                self.energy,
                self.treble,
                self.bass,
            ],
            // The sun's centre a third of a radius above the far edge of the
            // land, so most of the disc -- and its banded lower half -- is in
            // the sky rather than behind the mountains.
            sun: [
                sun[0],
                sun[1] + sun_radius * 0.35,
                sun_radius * (1.0 + SUN_SWELL * swell),
                aspect,
            ],
            sky: [swell, RANGE_DB, 0.0, sun[1]],
        }
    }
}

impl Visual for NightDrive {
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
        if let Some(row) = resample(frame) {
            self.advance(queue, frame, &row);
        }
        let drawing = self.history.filled() > 0;
        if drawing {
            queue.write_buffer(
                &self.scene_buffer,
                0,
                bytemuck::bytes_of(&self.uniform(&frame.musical, frame.gain)),
            );
        }

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("night-drive-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("night-drive-pass"),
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
            // Nothing measured is nothing drawn -- not an empty road under a
            // sky, which would be a picture of music that was never played.
            if drawing {
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_pipeline(&self.sky_pipeline);
                pass.draw(0..3, 0..1);
                pass.set_pipeline(&self.land_pipeline);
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
    fn the_sun_sits_on_the_horizon_ahead_at_every_window_shape() {
        for (width, height) in [
            (640, 360),
            (1280, 720),
            (3440, 1440),
            (480, 480),
            (600, 900),
        ] {
            let aspect = width as f32 / height as f32;
            let sun = view_projection(eye_at(0.0, 0.0), aspect).project(horizon_point());
            assert!(sun[0].abs() < 0.05, "{width}x{height}: sun at x={}", sun[0]);
            assert!(
                (-0.2..0.6).contains(&sun[1]),
                "{width}x{height}: horizon at y={}",
                sun[1]
            );
        }
    }

    #[test]
    fn the_road_ahead_is_in_view_and_the_eye_is_above_it() {
        let view_proj = view_projection(eye_at(0.0, 0.0), 16.0 / 9.0);
        let ahead = view_proj.project([0.0, 0.0, -3.0]);
        assert!(
            ahead[1] < 0.0 && ahead[1] > -1.0,
            "road 3 units ahead at y={}",
            ahead[1]
        );
        const { assert!(EYE_HEIGHT - BOB > 0.3) };
    }

    #[test]
    fn the_dashes_and_grid_survive_the_along_wrap() {
        assert_eq!(ALONG_WRAP % 6, 0);
        assert_eq!(ALONG_WRAP % 2, 0);
    }

    #[test]
    fn the_bands_are_resampled_by_frequency() {
        let centres: Vec<f32> = (0..64)
            .map(|i| 20.0 * 1000f32.powf(i as f32 / 63.0))
            .collect();
        let levels: Vec<f32> = centres
            .iter()
            .map(|hz| if *hz < 150.0 { 0.0 } else { -72.0 })
            .collect();
        let frame = VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0).with_spectrum(&levels, &centres);
        let row = resample(&frame).expect("a spectrum");
        let (bass, treble, _) = summarise(&row, 1.0);
        assert!(bass > 0.5, "bass {bass}");
        assert!(treble < 0.01, "treble {treble}");
        let empty = VisualFrame::new(&[], 2, 48_000, 1.0 / 60.0);
        assert!(resample(&empty).is_none());
    }

    #[test]
    fn the_grid_covers_every_row_and_column() {
        let indices = grid_indices();
        assert_eq!(indices.len(), (ROWS - 1) * (COLUMNS - 1) * 6);
        assert_eq!(
            *indices.iter().max().expect("indices") as usize,
            ROWS * COLUMNS - 1
        );
    }
}
