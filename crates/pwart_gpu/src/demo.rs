//! M0 learning scenes. Replaced by the instanced `shape` pipeline in M1.

use bytemuck::{Pod, Zeroable};
use pwart_core::{Color, Rect};

/// What to draw until `Picture` exists.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DemoScene {
    Clear,
    Triangle,
    /// `rect` is in device pixels.
    Rect {
        rect: Rect,
        color: Color,
    },
}

pub(crate) struct TrianglePipeline {
    pipeline: wgpu::RenderPipeline,
}

impl TrianglePipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/triangle.wgsl"));
        Self {
            pipeline: create_pipeline(device, "triangle", &shader, &[], format),
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        // No vertex buffer: the shader derives positions from the vertex index.
        pass.draw(0..3, 0..1);
    }
}

/// Mirrors `struct Uniforms` in `rect.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RectUniforms {
    /// left, top, right, bottom in device pixels.
    rect: [f32; 4],
    /// Premultiplied.
    color: [f32; 4],
    /// Target size in device pixels.
    viewport: [f32; 2],
    /// WGSL rounds the struct size up to 16 bytes because of the `vec4` members.
    _padding: [f32; 2],
}

pub(crate) struct RectPipeline {
    pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

impl RectPipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/rect.wgsl"));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rect"),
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
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rect uniforms"),
            size: size_of::<RectUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rect"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            }],
        });
        Self {
            pipeline: create_pipeline(device, "rect", &shader, &[Some(&layout)], format),
            uniforms,
            bind_group,
        }
    }

    pub fn upload(&self, queue: &wgpu::Queue, rect: Rect, color: Color, viewport: [f32; 2]) {
        let data = RectUniforms {
            rect: [rect.left, rect.top, rect.right, rect.bottom],
            color: color.premultiplied(),
            viewport,
            _padding: [0.0; 2],
        };
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&data));
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        // Two triangles.
        pass.draw(0..6, 0..1);
    }
}

fn create_pipeline(
    device: &wgpu::Device,
    label: &str,
    shader: &wgpu::ShaderModule,
    bind_group_layouts: &[Option<&wgpu::BindGroupLayout>],
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        // The default does not cull, so winding order does not matter for 2D.
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use std::mem::offset_of;

    use super::*;

    #[test]
    fn rect_uniforms_match_wgsl_layout() {
        assert_eq!(offset_of!(RectUniforms, rect), 0);
        assert_eq!(offset_of!(RectUniforms, color), 16);
        assert_eq!(offset_of!(RectUniforms, viewport), 32);
        assert_eq!(size_of::<RectUniforms>(), 48);
    }
}
