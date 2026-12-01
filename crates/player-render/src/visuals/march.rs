//! The offscreen target a raymarched visual renders into and the upscale that
//! puts it on the surface -- decision 47's arrangement.
//!
//! Extracted 2026-12-03 when the aurora became the third visual to want it,
//! after the raymarched solid (which still carries its own copy, being
//! confirmed and untouched) and the kaleidoscope. A fullscreen march is priced
//! in fragments, so each visual chooses its own pixel cap, renders at that size
//! into linear `Rgba16Float`, and a second pass filters it up onto the surface.
//! What the march draws and how the upscale tone-maps it stay each visual's own
//! shader; the texture, the sampler, the present uniform and their bind group
//! are this.

use crate::attachments::BACKGROUND;

/// The march's own texture format: linear light, so exactly one pass converts
/// for the surface and an sRGB window and a `bgra8unorm` canvas cannot
/// disagree.
pub const MARCH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct PresentUniform {
    /// `[srgb_target, background r, g, b]`.
    settings: [f32; 4],
}

/// The march's size for a surface, honouring a cap on pixels: the surface's
/// own size whenever that is affordable, so the cap is a ceiling rather than a
/// policy.
pub fn march_size(width: u32, height: u32, max_pixels: f32) -> (u32, u32) {
    let (width, height) = (width.max(1), height.max(1));
    let pixels = width as f32 * height as f32;
    if pixels <= max_pixels {
        return (width, height);
    }
    let scale = (max_pixels / pixels).sqrt();
    (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    )
}

/// The texture, sampler and present uniform, and the bind group the upscale
/// pass reads them through (bindings 2, 3 and 4, matching each visual's
/// `fs_upscale`).
pub struct MarchTarget {
    label: &'static str,
    max_pixels: f32,
    view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    present_buffer: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
}

impl MarchTarget {
    pub fn new(
        device: &wgpu::Device,
        label: &'static str,
        width: u32,
        height: u32,
        max_pixels: f32,
    ) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some(label),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let present_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: std::mem::size_of::<PresentUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let view = Self::texture(device, label, width, height, max_pixels);
        let bind_group = Self::group(device, label, &layout, &view, &sampler, &present_buffer);
        Self {
            label,
            max_pixels,
            view,
            sampler,
            present_buffer,
            layout,
            bind_group,
        }
    }

    fn texture(
        device: &wgpu::Device,
        label: &str,
        width: u32,
        height: u32,
        max_pixels: f32,
    ) -> wgpu::TextureView {
        let (width, height) = march_size(width, height, max_pixels);
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: MARCH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    }

    fn group(
        device: &wgpu::Device,
        label: &str,
        layout: &wgpu::BindGroupLayout,
        view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        present: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(view),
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

    /// The layout the visual's upscale pipeline is built against.
    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    /// The march pass's colour attachment.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// The upscale pass's bind group.
    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    /// Rebuilds the texture for a new surface size.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.view = Self::texture(device, self.label, width, height, self.max_pixels);
        self.bind_group = Self::group(
            device,
            self.label,
            &self.layout,
            &self.view,
            &self.sampler,
            &self.present_buffer,
        );
    }

    /// Writes what the upscale needs to know about the surface: whether it
    /// encodes sRGB, and the background the march is composed over.
    pub fn write_present(&self, queue: &wgpu::Queue, srgb: f32) {
        let [r, g, b] = BACKGROUND;
        queue.write_buffer(
            &self.present_buffer,
            0,
            bytemuck::bytes_of(&PresentUniform {
                settings: [srgb, r as f32, g as f32, b as f32],
            }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_march_runs_at_the_surface_size_until_the_cap() {
        assert_eq!(march_size(1920, 1080, 3_000_000.0), (1920, 1080));
        let (w, h) = march_size(3840, 2160, 3_000_000.0);
        assert!((w * h) as f32 <= 3_000_000.0 * 1.01);
        assert!(((w as f32 / h as f32) - 16.0 / 9.0).abs() < 0.01);
    }
}
