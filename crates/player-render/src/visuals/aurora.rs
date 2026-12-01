//! Aurora: northern lights over a frozen lake (2026-12-03). The gallery's
//! third scene, after Night drive and Moonlit ocean.
//!
//! **The curtains are the spectrum laid across the sky**: bass at the left,
//! treble at the right, and each stretch of curtain hangs as tall and burns as
//! bright as its band is loud. A real aurora is thin glowing sheets seen
//! through, so the shader marches up through a stack of layers and gathers
//! light wherever a sheet passes -- which is what gives the vertical rays and
//! the depth -- and the ice reflects all of it.
//!
//! - **Loudness sets how fast the curtains fold and drift**, on a clock
//!   integrated in seconds.
//! - **Onsets flare the light** (decision 43's idempotent envelope), **a
//!   believed beat** swells the folds (decision 45), **the treble** twinkles
//!   the stars, and **the centroid** tints the curtains' upper fringe through
//!   the shared [`palette`].
//! - The bands are followed slowly on the way down: an aurora brightens fast
//!   and fades over a second or two, which is also what makes it read as one.
//!
//! No DSP (decision 2): the bands are resampled onto 32 frequencies and
//! followed. Nothing measured draws nothing; a feed that stops holds still.

use crate::attachments::{background, shader_source, target_is_srgb};
use crate::visual::{Gpu, Musical, Visual, VisualFrame};

use super::march::{MarchTarget, MARCH_FORMAT};
use super::palette::hue_for_centroid;
use super::scale::{gain_db, normalise};

/// The spectrum axis the curtains are laid along, left to right.
const POINTS: usize = 32;
const LOW_HZ: f32 = 40.0;
const HIGH_HZ: f32 = 12_000.0;

/// Followers and the onset envelope, per second: a quick rise, a slow fade.
const ATTACK_RATE: f32 = 9.0;
const RELEASE_RATE: f32 = 1.4;
const ONSET_DECAY: f32 = 1.8;

/// How fast the curtains fold and drift, quiet and loud.
const FLOW_QUIET: f32 = 0.18;
const FLOW_LOUD: f32 = 0.55;

/// The camera: standing on the ice, looking out and a little up.
const EYE_HEIGHT: f32 = 1.6;
const LOOK_AT: [f32; 3] = [0.0, 11.0, -100.0];
const FOV_Y_DEGREES: f32 = 56.0;
const YAW_SWAY: f32 = 0.035;

/// The most fragments the march may cost. Forty-eight layers of curtain per
/// sky pixel, and half as many again for the ice's reflection, is the heaviest
/// march here -- but an aurora is soft, so it renders at about 0.8x linear
/// resolution at 1080p and is filtered up, which costs nothing visible.
///
/// Measured 2026-12-03 against the vectorscope at 1080p (readback cancels
/// out): 7.25ms against 2.10 at full resolution before the march was trimmed
/// (sines for the rays, half the layers for the reflection, stopping at the
/// tallest curtain), 5.25 after, and the cap takes the rest.
const MAX_MARCH_PIXELS: f32 = 1_400_000.0;

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct SceneUniform {
    eye: [f32; 4],
    forward: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    /// `[hue, onset envelope, treble, beat swell]`.
    light: [f32; 4],
    /// `[flow, srgb_target, has_spectrum, mean level]`.
    motion: [f32; 4],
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

pub struct Aurora {
    march_pipeline: wgpu::RenderPipeline,
    upscale_pipeline: wgpu::RenderPipeline,
    scene_buffer: wgpu::Buffer,
    march_bind_group: wgpu::BindGroup,
    target: MarchTarget,
    levels: [f32; POINTS],
    measured: bool,
    flow: f32,
    seconds: f32,
    treble: f32,
    energy: f32,
    width: u32,
    height: u32,
    srgb: f32,
}

impl Aurora {
    pub(crate) fn new(gpu: &Gpu, width: u32, height: u32) -> Self {
        let Gpu { device, format, .. } = *gpu;
        let srgb = target_is_srgb(format);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("aurora-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_source(include_str!("aurora.wgsl"))),
        });
        let scene_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("aurora-scene"),
            size: std::mem::size_of::<SceneUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let march_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("aurora-march-layout"),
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
            label: Some("aurora-march-bind-group"),
            layout: &march_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: scene_buffer.as_entire_binding(),
            }],
        });
        let target = MarchTarget::new(device, "aurora-march", width, height, MAX_MARCH_PIXELS);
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
        let march_pipeline = pipeline("aurora-march", &march_layout, "fs_march", MARCH_FORMAT);
        let upscale_pipeline = pipeline("aurora-upscale", target.layout(), "fs_upscale", format);

        Self {
            march_pipeline,
            upscale_pipeline,
            scene_buffer,
            march_bind_group,
            target,
            levels: [0.0; POINTS],
            measured: false,
            flow: 0.0,
            seconds: 0.0,
            treble: 0.0,
            energy: 0.0,
            width: width.max(1),
            height: height.max(1),
            srgb,
        }
    }

    fn advance(&mut self, measured: &[f32; POINTS], musical: &Musical, seconds: f32) {
        let seconds = seconds.max(0.0);
        if !self.measured {
            // The first measurement is taken whole rather than followed up
            // from nothing: with this visual's slow followers that would be
            // seconds of empty sky at the start of every listen -- the reason
            // Night drive lays its whole road at once.
            self.levels = *measured;
            self.treble = measured[POINTS - 8..].iter().sum::<f32>() / 8.0;
        }
        for (level, target) in self.levels.iter_mut().zip(measured) {
            *level = follow(*level, *target, seconds);
        }
        let treble = measured[POINTS - 8..].iter().sum::<f32>() / 8.0;
        self.treble = follow(self.treble, treble, seconds);
        self.energy = (self.energy - ONSET_DECAY * seconds).max(musical.onset.clamp(0.0, 1.0));
        let loudness = self.mean_level();
        self.flow += seconds * (FLOW_QUIET + (FLOW_LOUD - FLOW_QUIET) * loudness);
        self.seconds += seconds;
        self.measured = true;
    }

    fn mean_level(&self) -> f32 {
        self.levels.iter().sum::<f32>() / POINTS as f32
    }

    fn uniform(&self, musical: &Musical) -> SceneUniform {
        let aspect = self.width as f32 / self.height.max(1) as f32;
        let tan_half = (FOV_Y_DEGREES.to_radians() * 0.5).tan() / aspect.min(1.0);
        let eye = [0.0, EYE_HEIGHT, 0.0];
        let yaw = YAW_SWAY * (self.seconds * 0.05).sin();
        let target = [
            LOOK_AT[0] * yaw.cos() - LOOK_AT[2] * yaw.sin(),
            LOOK_AT[1],
            LOOK_AT[0] * yaw.sin() + LOOK_AT[2] * yaw.cos(),
        ];
        let forward = normalised([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
        let right = normalised(cross(forward, [0.0, 1.0, 0.0]));
        let up = cross(right, forward);
        SceneUniform {
            eye: [eye[0], eye[1], eye[2], self.seconds],
            forward: [forward[0], forward[1], forward[2], tan_half],
            right: [right[0], right[1], right[2], aspect],
            // How far up the tallest curtain can hang right now, the shader's
            // `top` for the loudest point -- where its march may stop.
            up: [
                up[0],
                up[1],
                up[2],
                0.12 + 0.88 * self.levels.iter().cloned().fold(0.0, f32::max),
            ],
            light: [
                hue_for_centroid(musical.centroid_hz),
                self.energy,
                self.treble,
                beat_swell(musical),
            ],
            motion: [
                // Wrapped well inside f32's exact range; every use of it in
                // the shader is a sine or a noise lookup that a jump of whole
                // thousands would show, so the wrap is long rather than tight.
                self.flow % 10_000.0,
                self.srgb,
                if self.measured { 1.0 } else { 0.0 },
                self.mean_level(),
            ],
            levels: std::array::from_fn(|v| std::array::from_fn(|j| self.levels[v * 4 + j])),
        }
    }
}

impl Visual for Aurora {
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
            label: Some("aurora-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("aurora-march-pass"),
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
                label: Some("aurora-upscale-pass"),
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
    fn the_curtains_read_the_spectrum_left_to_right() {
        let centres: Vec<f32> = (0..64)
            .map(|i| 20.0 * 1000f32.powf(i as f32 / 63.0))
            .collect();
        let levels: Vec<f32> = centres
            .iter()
            .map(|hz| if *hz < 150.0 { 0.0 } else { -72.0 })
            .collect();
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
    fn the_fade_is_slower_than_the_rise() {
        let risen = follow(0.0, 1.0, 0.25);
        let fallen = 1.0 - follow(1.0, 0.0, 0.25);
        assert!(
            risen > fallen,
            "rose {risen}, fell {fallen} in a quarter second"
        );
    }

    #[test]
    fn the_axis_runs_low_to_high() {
        let f = axis_frequencies();
        assert!((f[0] - LOW_HZ).abs() < 1e-3 && (f[POINTS - 1] - HIGH_HZ).abs() < 1.0);
        assert!(f.windows(2).all(|p| p[0] < p[1]));
    }
}
