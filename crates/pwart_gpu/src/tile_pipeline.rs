use bytemuck::{Pod, Zeroable, cast_slice};
use pwart_hal::{
    Attribute, Backend, Binding, Blend, BlendFactor, BufferUsage, Load, OutOfMemory,
    PipelineDescriptor, RenderPass, Resource, ShaderSource, TextureDescriptor, TextureFormat,
};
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
pub(crate) struct TilePipeline<B: Backend> {
    pipeline: B::Pipeline,
    layout: B::BindGroupLayout,
    instances: GrowBuffer<B>,
    format: TextureFormat,
}

/// All tiles, as layers of one texture.
pub(crate) struct TileTexture<B: Backend> {
    pub texture: B::Texture,
    bind_group: B::BindGroup,
}

/// Where a picture goes, in pixels of the target.
pub(crate) struct Placement {
    pub target_size: (u32, u32),
    /// Nothing outside of it is changed.
    pub area: PixelRect,
    /// Position of the origin of the picture.
    pub origin: (i32, i32),
}

impl<B: Backend> TilePipeline<B> {
    pub fn new(gpu: &B, format: TextureFormat) -> Result<Self, OutOfMemory> {
        let layout = gpu.create_bind_group_layout("tiles", &[Binding::TextureArray]);
        let shader = gpu.create_shader(&ShaderSource {
            label: "tiles",
            wgsl: include_str!("shaders/tiles.wgsl"),
        });
        let pipeline = gpu.create_pipeline(&PipelineDescriptor {
            label: "tiles",
            shader: &shader,
            vertex_entry: "vs_main",
            fragment_entry: "fs_main",
            layouts: &[&layout],
            attributes: &[Attribute::Float32x4, Attribute::Sint32x2, Attribute::Uint32],
            target_format: format,
            blend: Some(Blend {
                source: BlendFactor::One,
                target: BlendFactor::OneMinusSourceAlpha,
            }),
        });
        Ok(Self {
            pipeline,
            layout,
            instances: GrowBuffer::new(gpu, "tiles", BufferUsage::Vertex)?,
            format,
        })
    }

    pub fn create_texture(
        &self,
        gpu: &B,
        size: u32,
        count: u32,
    ) -> Result<TileTexture<B>, OutOfMemory> {
        let texture = gpu.create_texture(&TextureDescriptor {
            label: "tiles",
            width: size,
            height: size,
            layers: Some(count),
            format: self.format,
            is_target: false,
        })?;
        Ok(TileTexture {
            bind_group: gpu.create_bind_group(
                "tiles",
                &self.layout,
                &[Resource::Texture(&texture)],
            ),
            texture,
        })
    }

    /// What `draw` needs for the given tiles. Returns how many bytes were sent.
    pub fn upload(&mut self, gpu: &B, tiles: &[VisibleTile], to: &Placement) -> Result<u64, Error> {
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
        self.instances.reserve(gpu, bytes.len())?;
        self.instances.write(gpu, bytes);
        Ok(bytes.len() as u64)
    }

    /// `upload` must have been called for the same number of tiles.
    pub fn draw(
        &self,
        recorder: &mut Recorder<B>,
        tiles: &TileTexture<B>,
        count: usize,
        target: &B::Texture,
        load: Load,
    ) {
        let mut pass = recorder.begin_pass("tiles", target, load);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &tiles.bind_group, 0);
        pass.set_instance_buffer(self.instances.buffer());
        pass.draw(6, 0..count as u32);
    }
}
