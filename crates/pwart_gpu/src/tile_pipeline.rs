use bytemuck::{Pod, Zeroable, cast_slice};
use pwart_raster::PixelRect;

use crate::{Error, buffer::GrowBuffer, recorder::Recorder, tiles::VisibleTile};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct TileInstance {
    /// Left, top, right and bottom in NDC.
    edges: [f32; 4],
    /// From pixels of the target to pixels of the tile.
    offset: [i32; 2],
    layer: u32,
}

/// Puts tiles onto a target, all in one draw call.
pub(crate) struct TilePipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    instances: GrowBuffer,
    format: wgpu::TextureFormat,
}

/// All tiles, as layers of one texture.
pub(crate) struct TileTexture {
    pub texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

/// Where a picture goes, in pixels of the target.
pub(crate) struct Placement {
    pub target_size: (u32, u32),
    /// Nothing outside of it is changed.
    pub area: PixelRect,
    /// Position of the origin of the picture.
    pub origin: (i32, i32),
}

impl TilePipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tiles"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/tiles.wgsl"));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tiles"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tiles"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<TileInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x4, 1 => Sint32x2, 2 => Uint32
                    ],
                })],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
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
        });
        Self {
            pipeline,
            layout,
            instances: GrowBuffer::new(device, "tiles", wgpu::BufferUsages::VERTEX),
            format,
        }
    }

    pub fn create_texture(&self, device: &wgpu::Device, size: u32, count: u32) -> TileTexture {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tiles"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: count,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tiles"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        TileTexture {
            texture,
            bind_group,
        }
    }

    /// What `draw` needs for the given tiles. Returns how many bytes were sent.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tiles: &[VisibleTile],
        to: &Placement,
    ) -> Result<u64, Error> {
        let (width, height) = (to.target_size.0 as f32, to.target_size.1 as f32);
        let (x, y) = to.origin;
        let instances: Vec<TileInstance> = tiles
            .iter()
            .map(|tile| {
                let on_target = PixelRect::new(
                    tile.area.left.saturating_add(x),
                    tile.area.top.saturating_add(y),
                    tile.area.right.saturating_add(x),
                    tile.area.bottom.saturating_add(y),
                );
                let shown = on_target.intersection(to.area);
                TileInstance {
                    edges: [
                        shown.left as f32 / width * 2.0 - 1.0,
                        1.0 - shown.top as f32 / height * 2.0,
                        shown.right as f32 / width * 2.0 - 1.0,
                        1.0 - shown.bottom as f32 / height * 2.0,
                    ],
                    offset: [-on_target.left, -on_target.top],
                    layer: tile.layer,
                }
            })
            .collect();
        let bytes: &[u8] = cast_slice(&instances);
        self.instances.reserve(device, bytes.len())?;
        queue.write_buffer(self.instances.buffer(), 0, bytes);
        Ok(bytes.len() as u64)
    }

    /// `upload` must have been called for the same number of tiles.
    pub fn draw(
        &self,
        recorder: &mut Recorder,
        tiles: &TileTexture,
        count: usize,
        target: &wgpu::TextureView,
        load: wgpu::LoadOp<wgpu::Color>,
    ) {
        let mut pass = recorder.begin_pass("tiles", target, load);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &tiles.bind_group, &[]);
        pass.set_vertex_buffer(0, self.instances.buffer().slice(..));
        pass.draw(0..6, 0..count as u32);
    }
}
