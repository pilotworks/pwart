use bytemuck::cast_slice;
use pwart_core::{BlendMode, Color, Rect};

use crate::{
    Error,
    atlas::Atlas,
    buffer::GrowBuffer,
    images::ImageCache,
    layers::{Backdrop, LayerPool, texture_size},
    plan::{Batch, BatchBlend, BatchTexture, Caches, Instance, LayerPlan, Plan},
};

/// Number of storage buffers, bound after the frame uniforms.
const TABLES: usize = 6;
const FIRST_ATLAS_BINDING: u32 = TABLES as u32 + 1;

/// Size of `struct Frame` in the shader.
const FRAME_SIZE: u64 = size_of::<[f32; 4]>() as u64;

/// The blend modes that hardware can do.
const FIXED_MODES: [BlendMode; 6] = [
    BlendMode::SrcOver,
    BlendMode::DstOver,
    BlendMode::DstOut,
    BlendMode::SrcAtop,
    BlendMode::Xor,
    BlendMode::Plus,
];

/// What to draw into.
pub(crate) struct Target<'a> {
    pub view: &'a wgpu::TextureView,
    /// `None` keeps the previous content.
    pub clear: Option<Color>,
}

/// Draws everything in a `Plan`.
pub(crate) struct ShapePipeline {
    /// One for each of `FIXED_MODES`.
    fixed: [wgpu::RenderPipeline; 6],
    /// For all other modes.
    backdrop_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    /// One `Frame` per layer, selected by a dynamic offset.
    frames: GrowBuffer,
    /// In binding order: transforms, paints, stops, rrects, clips, masks.
    tables: [GrowBuffer; TABLES],
    instances: GrowBuffer,
    images: ImageCache,
    /// In binding order: masks, small images.
    atlases: [Atlas; 2],
    layers: LayerPool,
    backdrop: Backdrop,
}

impl ShapePipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let storage = wgpu::BufferBindingType::Storage { read_only: true };
        let mut entries = vec![wgpu::BindGroupLayoutEntry {
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: None,
            },
            ..layout_entry(0, wgpu::BufferBindingType::Uniform)
        }];
        entries.extend((1..=TABLES as u32).map(|binding| layout_entry(binding, storage)));
        entries.extend([0, 1].map(|i| wgpu::BindGroupLayoutEntry {
            binding: FIRST_ATLAS_BINDING + i,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                // The shader only uses `textureLoad`.
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        }));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shape"),
            entries: &entries,
        });
        let frames = GrowBuffer::new(device, "layer uniforms", wgpu::BufferUsages::UNIFORM);
        let tables = [
            "transforms",
            "paints",
            "gradient stops",
            "rrects",
            "clips",
            "masks",
        ]
        .map(|label| GrowBuffer::new(device, label, wgpu::BufferUsages::STORAGE));
        let instances = GrowBuffer::new(device, "instances", wgpu::BufferUsages::VERTEX);
        let images = ImageCache::new(device);
        let atlases = [
            Atlas::new(device, "mask atlas", wgpu::TextureFormat::R8Unorm),
            Atlas::new(device, "small image atlas", wgpu::TextureFormat::Rgba8Unorm),
        ];

        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/shape.wgsl"));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shape"),
            bind_group_layouts: &[Some(&layout), Some(images.layout()), Some(images.layout())],
            immediate_size: 0,
        });
        let pipeline = |blend| create_pipeline(device, &shader, &pipeline_layout, format, blend);
        Self {
            fixed: FIXED_MODES.map(|mode| pipeline(BatchBlend::Fixed(mode))),
            backdrop_pipeline: pipeline(BatchBlend::Backdrop),
            layers: LayerPool::new(format),
            backdrop: Backdrop::new(device, images.layout(), format),
            bind_group: create_bind_group(device, &layout, &frames, &tables, &atlases),
            layout,
            frames,
            tables,
            instances,
            images,
            atlases,
        }
    }

    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        plan: &Plan,
        caches: &mut Caches,
        target_size: (u32, u32),
    ) -> Result<(), Error> {
        self.images.evict_dropped();
        for image in &plan.images {
            self.images.ensure(device, queue, image)?;
        }

        let contents: [&[u8]; TABLES] = [
            cast_slice(&plan.transforms),
            cast_slice(&plan.paints),
            cast_slice(&plan.stops),
            cast_slice(&plan.rrects),
            cast_slice(&plan.clips),
            cast_slice(&plan.masks),
        ];
        let [mask_atlas, image_atlas] = &mut self.atlases;
        let mut replaced = mask_atlas.sync(device, queue, &mut caches.masks.slots);
        replaced |= image_atlas.sync(device, queue, &mut caches.small_images);

        // One per layer, as far apart as dynamic offsets have to be.
        let limits = device.limits();
        let stride = limits.min_uniform_buffer_offset_alignment as usize;
        let mut frames = vec![0; stride * plan.layers.len()];
        for (index, layer) in plan.layers.iter().enumerate() {
            let (width, height) = if index + 1 == plan.layers.len() {
                target_size
            } else {
                layer_size(layer, limits.max_texture_dimension_2d)
            };
            let frame = [
                width as f32,
                height as f32,
                layer.region.left,
                layer.region.top,
            ];
            let bytes: &[u8] = cast_slice(&frame);
            frames[index * stride..][..bytes.len()].copy_from_slice(bytes);
        }

        let mut result = Ok(());
        match self.frames.reserve(device, frames.len()) {
            Ok(grown) => replaced |= grown,
            Err(e) => result = Err(e),
        }
        for (table, bytes) in self.tables.iter_mut().zip(contents) {
            match table.reserve(device, bytes.len()) {
                Ok(grown) => replaced |= grown,
                Err(e) => result = Err(e),
            }
        }
        // Even after an error, so the bind group never points at old buffers.
        if replaced {
            self.bind_group = create_bind_group(
                device,
                &self.layout,
                &self.frames,
                &self.tables,
                &self.atlases,
            );
        }
        result?;
        let instances: &[u8] = cast_slice(&plan.instances);
        self.instances.reserve(device, instances.len())?;

        queue.write_buffer(self.frames.buffer(), 0, &frames);
        for (table, bytes) in self.tables.iter().zip(contents) {
            queue.write_buffer(table.buffer(), 0, bytes);
        }
        queue.write_buffer(self.instances.buffer(), 0, instances);
        Ok(())
    }

    /// Records everything, layer by layer. Returns the number of render passes.
    ///
    /// `upload` must have been called with the same plan.
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        plan: &Plan,
        target: &Target<'_>,
    ) -> usize {
        let limits = device.limits();
        let mut passes = 0;
        // Index into the pool, for each layer that is finished.
        let mut finished: Vec<usize> = Vec::new();
        for (index, layer) in plan.layers.iter().enumerate() {
            let is_target = index + 1 == plan.layers.len();
            let texture = if is_target {
                target.view.texture()
            } else {
                let size = layer_size(layer, limits.max_texture_dimension_2d);
                let slot = self.layers.acquire(device, self.images.layout(), size);
                finished.push(slot);
                &self.layers.get(slot).texture
            };
            let batches = || layer.batches.iter().map(|i| &plan.batches[*i as usize]);
            if batches().any(|batch| batch.blend == BatchBlend::Backdrop) {
                let (width, height) = (texture.width(), texture.height());
                self.backdrop
                    .reserve(device, self.images.layout(), width, height);
            }
            let offset = index as u32 * limits.min_uniform_buffer_offset_alignment;
            let recording = LayerRecording {
                pipeline: self,
                plan,
                layer,
                frame_offset: offset,
                finished: &finished,
                texture,
                view: if is_target {
                    target.view
                } else {
                    &self.layers.get(finished[index]).view
                },
            };
            let load = if layer.starts_like_target {
                match target.clear {
                    Some(color) => wgpu::LoadOp::Clear(to_wgpu(color)),
                    None => wgpu::LoadOp::Load,
                }
            } else {
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
            };
            passes += recording.record(encoder, load);
            for child in &layer.children {
                self.layers.release(finished[*child as usize]);
            }
        }
        self.layers.end_frame();
        passes
    }

    fn texture_bind_group(
        &self,
        plan: &Plan,
        finished: &[usize],
        texture: Option<BatchTexture>,
    ) -> &wgpu::BindGroup {
        match texture {
            None => self.images.bind_group(None),
            Some(BatchTexture::Image(index)) => {
                self.images.bind_group(Some(&plan.images[index as usize]))
            }
            Some(BatchTexture::Layer(index)) => {
                &self.layers.get(finished[index as usize]).bind_group
            }
        }
    }

    fn pipeline(&self, blend: BatchBlend) -> &wgpu::RenderPipeline {
        let fixed = |mode| FIXED_MODES.iter().position(|m| *m == mode);
        match blend {
            BatchBlend::Fixed(mode) => fixed(mode).map(|i| &self.fixed[i]),
            BatchBlend::Backdrop => None,
        }
        .unwrap_or(&self.backdrop_pipeline)
    }

    #[cfg(test)]
    pub fn layer_textures(&self) -> usize {
        self.layers.len()
    }

    #[cfg(test)]
    pub fn cached_images(&self) -> usize {
        self.images.len()
    }
}

/// Everything needed to record the passes of one layer.
struct LayerRecording<'a> {
    pipeline: &'a ShapePipeline,
    plan: &'a Plan,
    layer: &'a LayerPlan,
    frame_offset: u32,
    finished: &'a [usize],
    texture: &'a wgpu::Texture,
    view: &'a wgpu::TextureView,
}

impl LayerRecording<'_> {
    /// A new pass begins wherever the target has to be copied. Returns the number
    /// of passes.
    fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        first: wgpu::LoadOp<wgpu::Color>,
    ) -> usize {
        let mut batches = self
            .layer
            .batches
            .iter()
            .map(|i| &self.plan.batches[*i as usize])
            .peekable();
        let mut load = first;
        // The batch that the last copy was made for.
        let mut waiting: Option<&Batch> = None;
        let mut passes = 0;
        loop {
            {
                let mut pass = self.begin_pass(encoder, load);
                if let Some(batch) = waiting.take() {
                    self.draw(&mut pass, batch);
                }
                while let Some(batch) = batches.next_if(|b| b.blend != BatchBlend::Backdrop) {
                    self.draw(&mut pass, batch);
                }
            }
            passes += 1;
            load = wgpu::LoadOp::Load;
            waiting = batches.next();
            let Some(batch) = waiting else {
                return passes;
            };
            self.copy_backdrop(encoder, batch.bounds);
        }
    }

    fn begin_pass<'e>(
        &self,
        encoder: &'e mut wgpu::CommandEncoder,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> wgpu::RenderPass<'e> {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("layer"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: self.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        let pipeline = self.pipeline;
        pass.set_bind_group(0, &pipeline.bind_group, &[self.frame_offset]);
        pass.set_bind_group(2, &pipeline.backdrop.bind_group, &[]);
        pass.set_vertex_buffer(0, pipeline.instances.buffer().slice(..));
        pass
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, batch: &Batch) {
        let pipeline = self.pipeline;
        pass.set_pipeline(pipeline.pipeline(batch.blend));
        let texture = pipeline.texture_bind_group(self.plan, self.finished, batch.texture);
        pass.set_bind_group(1, texture, &[]);
        pass.draw(0..6, batch.instances.clone());
    }

    /// Copies the given device pixels, keeping their place in the texture.
    fn copy_backdrop(&self, encoder: &mut wgpu::CommandEncoder, bounds: Rect) {
        let region = self.layer.region;
        let area = bounds.round_out().intersection(region);
        if area.is_empty() {
            return;
        }
        let origin = wgpu::Origin3d {
            x: (area.left - region.left) as u32,
            y: (area.top - region.top) as u32,
            z: 0,
        };
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                origin,
                ..self.texture.as_image_copy()
            },
            wgpu::TexelCopyTextureInfo {
                origin,
                ..self.pipeline.backdrop.texture.as_image_copy()
            },
            wgpu::Extent3d {
                width: area.width() as u32,
                height: area.height() as u32,
                depth_or_array_layers: 1,
            },
        );
    }
}

fn layer_size(layer: &LayerPlan, max: u32) -> (u32, u32) {
    let region = layer.region;
    texture_size(region.width() as u32, region.height() as u32, max)
}

fn to_wgpu(color: Color) -> wgpu::Color {
    let [r, g, b, a] = color.premultiplied().map(f64::from);
    wgpu::Color { r, g, b, a }
}

fn layout_entry(binding: u32, ty: wgpu::BufferBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn create_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frames: &GrowBuffer,
    tables: &[GrowBuffer; TABLES],
    atlases: &[Atlas; 2],
) -> wgpu::BindGroup {
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: frames.buffer(),
            offset: 0,
            // One of them. The dynamic offset says which.
            size: wgpu::BufferSize::new(FRAME_SIZE),
        }),
    }];
    let tables = (1..).zip(tables);
    entries.extend(tables.map(|(binding, table)| wgpu::BindGroupEntry {
        binding,
        resource: table.buffer().as_entire_binding(),
    }));
    let views = (FIRST_ATLAS_BINDING..).zip(atlases);
    entries.extend(views.map(|(binding, atlas)| wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(atlas.view()),
    }));
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("shape"),
        layout,
        entries: &entries,
    })
}

/// `Fa` and `Fb` of the specification, for premultiplied colors.
fn blend_state(blend: BatchBlend) -> wgpu::BlendState {
    use wgpu::BlendFactor::{DstAlpha, One, OneMinusDstAlpha, OneMinusSrcAlpha, Zero};
    let (src_factor, dst_factor) = match blend {
        BatchBlend::Fixed(BlendMode::DstOver) => (OneMinusDstAlpha, One),
        BatchBlend::Fixed(BlendMode::DstOut) => (Zero, OneMinusSrcAlpha),
        BatchBlend::Fixed(BlendMode::SrcAtop) => (DstAlpha, OneMinusSrcAlpha),
        BatchBlend::Fixed(BlendMode::Xor) => (OneMinusDstAlpha, OneMinusSrcAlpha),
        BatchBlend::Fixed(BlendMode::Plus) => (One, One),
        BatchBlend::Fixed(_) => (One, OneMinusSrcAlpha),
        // The shader has done everything.
        BatchBlend::Backdrop => (One, Zero),
    };
    let component = wgpu::BlendComponent {
        src_factor,
        dst_factor,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState {
        color: component,
        alpha: component,
    }
}

fn create_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
    blend: BatchBlend,
) -> wgpu::RenderPipeline {
    let label = format!("shape {blend:?}");
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(&label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<Instance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x4, 1 => Float32x4, 2 => Uint32x4, 3 => Uint32
                ],
            })],
        },
        // The default does not cull, so mirrored transforms are fine.
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(match blend {
                BatchBlend::Fixed(_) => "fs_main",
                BatchBlend::Backdrop => "fs_backdrop",
            }),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(blend_state(blend)),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_a_pipeline_for_every_mode_the_hardware_can_do() {
        for mode in BlendMode::ALL {
            assert_eq!(
                FIXED_MODES.contains(&mode),
                mode.fades_with_source(),
                "{mode:?}"
            );
        }
    }
}
