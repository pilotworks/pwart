use std::ops::Range;

use bytemuck::cast_slice;
use pwart_core::{BlendMode, Color, Rect};

use crate::{
    Error,
    atlas::Atlas,
    buffer::GrowBuffer,
    filter_pipeline::FilterPipeline,
    images::ImageCache,
    layers::{Backdrop, LayerPool, texture_size},
    plan::{Batch, BatchBlend, BatchTexture, Caches, Instance, LayerPlan, Plan, Start},
    recorder::Recorder,
};

/// Number of storage buffers, bound after the frame uniforms.
const TABLES: usize = 7;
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
    /// In binding order: transforms, paints, stops, rrects, clips, masks,
    /// shadows.
    tables: [GrowBuffer; TABLES],
    instances: GrowBuffer,
    images: ImageCache,
    /// In binding order: masks, small images.
    atlases: [Atlas; 2],
    layers: LayerPool,
    filters: FilterPipeline,
    format: wgpu::TextureFormat,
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
            "shadows",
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
            layers: LayerPool::new(),
            filters: FilterPipeline::new(device, images.layout()),
            format,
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
    ) -> Result<u64, Error> {
        self.images.evict_dropped();
        let mut uploaded = 0;
        for image in &plan.images {
            uploaded += self.images.ensure(device, queue, image)?;
        }

        let contents: [&[u8]; TABLES] = [
            cast_slice(&plan.transforms),
            cast_slice(&plan.paints),
            cast_slice(&plan.stops),
            cast_slice(&plan.rrects),
            cast_slice(&plan.clips),
            cast_slice(&plan.masks),
            cast_slice(&plan.shadows),
        ];
        let [mask_atlas, image_atlas] = &mut self.atlases;
        uploaded += caches.masks.slots.upload_bytes() + caches.small_images.upload_bytes();
        let mut replaced = mask_atlas.sync(device, queue, &mut caches.masks.slots);
        replaced |= image_atlas.sync(device, queue, &mut caches.small_images);

        // One per layer, as far apart as dynamic offsets have to be.
        let limits = device.limits();
        let stride = limits.min_uniform_buffer_offset_alignment as usize;
        let target_id = plan.layers.last().map(|layer| layer.id);
        let mut frames = vec![0; stride * plan.layers.len()];
        for (index, layer) in plan.layers.iter().enumerate() {
            let (width, height) = if Some(layer.id) == target_id {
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
        self.filters.upload(device, queue, &plan.filter_passes)?;

        queue.write_buffer(self.frames.buffer(), 0, &frames);
        for (table, bytes) in self.tables.iter().zip(contents) {
            queue.write_buffer(table.buffer(), 0, bytes);
        }
        queue.write_buffer(self.instances.buffer(), 0, instances);
        let tables = contents.iter().map(|bytes| bytes.len()).sum::<usize>();
        Ok(uploaded + (frames.len() + tables + instances.len()) as u64)
    }

    /// Records everything, layer by layer.
    ///
    /// `upload` must have been called with the same plan.
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        recorder: &mut Recorder,
        plan: &Plan,
        target: &Target<'_>,
    ) {
        let limits = device.limits();
        // Drawing changes the pool, but nothing else.
        let mut pool = std::mem::take(&mut self.layers);
        // Index into the pool, for each layer that was begun. `usize::MAX` for others.
        let mut slots = vec![usize::MAX; plan.layer_count as usize];
        let target_id = plan.layers.last().map(|layer| layer.id);
        for (index, layer) in plan.layers.iter().enumerate() {
            let is_target = Some(layer.id) == target_id;
            let size = layer_size(layer, limits.max_texture_dimension_2d);
            let (texture, view) = if is_target {
                (target.view.texture().clone(), target.view.clone())
            } else {
                let slot = &mut slots[layer.id as usize];
                if *slot == usize::MAX {
                    *slot = pool.acquire(device, self.images.layout(), self.format, size);
                }
                let layer = pool.get(*slot);
                (layer.texture.clone(), layer.view.clone())
            };
            let mut batches = layer.batches.iter().map(|i| &plan.batches[*i as usize]);
            if batches.any(|batch| batch.blend == BatchBlend::Backdrop) {
                let (width, height) = (texture.width(), texture.height());
                self.backdrop
                    .reserve(device, self.images.layout(), width, height);
            }
            let offset = index as u32 * limits.min_uniform_buffer_offset_alignment;
            let mut recording = LayerRecording {
                pipeline: self,
                device,
                pool: &mut pool,
                plan,
                layer,
                frame_offset: offset,
                slots: &slots,
                size: (!is_target).then_some(size),
                texture,
                view,
            };
            let load = match (layer.starts_with, target.clear) {
                (Start::Transparent, _) => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                (Start::Target, Some(color)) => wgpu::LoadOp::Clear(to_wgpu(color)),
                (Start::Target, None) | (Start::EarlierParts, _) => wgpu::LoadOp::Load,
            };
            recording.record(recorder, load);
            for child in &layer.children {
                pool.release(slots[*child as usize]);
            }
            if layer.is_last && !is_target {
                let slot = slots[layer.id as usize];
                slots[layer.id as usize] =
                    self.filter(device, recorder, &mut pool, plan, &layer.filters, slot);
            }
        }
        pool.end_frame();
        self.layers = pool;
    }

    /// Applies filters to a texture of the pool, and gives it back. Returns the one
    /// with the result.
    fn filter(
        &self,
        device: &wgpu::Device,
        recorder: &mut Recorder,
        pool: &mut LayerPool,
        plan: &Plan,
        range: &Range<usize>,
        input: usize,
    ) -> usize {
        if range.is_empty() {
            return input;
        }
        let passes = &plan.filter_passes;
        let result = self
            .filters
            .encode(device, recorder, pool, passes, range.clone(), input);
        pool.release(input);
        result
    }

    fn pipeline(&self, blend: BatchBlend) -> &wgpu::RenderPipeline {
        let fixed = |mode| FIXED_MODES.iter().position(|m| *m == mode);
        match blend {
            BatchBlend::Fixed(mode) => fixed(mode).map(|i| &self.fixed[i]),
            BatchBlend::Backdrop => None,
        }
        .unwrap_or(&self.backdrop_pipeline)
    }

    /// See `LayerPool::max_bytes`.
    pub fn set_max_layer_bytes(&mut self, max: u64) {
        self.layers.max_bytes = max;
    }

    #[cfg(test)]
    pub fn layer_bytes(&self) -> u64 {
        self.layers.bytes()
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
    device: &'a wgpu::Device,
    pool: &'a mut LayerPool,
    plan: &'a Plan,
    layer: &'a LayerPlan,
    frame_offset: u32,
    /// Index into the pool, by the id of a layer.
    slots: &'a [usize],
    /// Of the layer, if its texture may be larger.
    size: Option<(u32, u32)>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl LayerRecording<'_> {
    /// A new pass begins wherever the target has to be copied.
    fn record(&mut self, recorder: &mut Recorder, first: wgpu::LoadOp<wgpu::Color>) {
        let plan = self.plan;
        let batches = self.layer.batches.iter();
        let mut batches = batches.map(|i| &plan.batches[*i as usize]).peekable();
        let mut load = first;
        // The batch that the last copy was made for, and its filtered backdrop.
        let mut waiting: Option<(&Batch, Option<usize>)> = None;
        loop {
            {
                let mut pass = self.begin_pass(recorder, load);
                if let Some((batch, filtered)) = waiting {
                    self.draw(&mut pass, batch, filtered);
                }
                while let Some(batch) = batches.next_if(|b| b.blend != BatchBlend::Backdrop) {
                    self.draw(&mut pass, batch, None);
                }
            }
            if let Some((_, Some(filtered))) = waiting {
                self.pool.release(filtered);
            }
            load = wgpu::LoadOp::Load;
            let Some(batch) = batches.next() else {
                return;
            };
            self.copy_backdrop(recorder, batch.bounds);
            waiting = Some((batch, self.filter_backdrop(recorder, batch)));
        }
    }

    /// Where the filtered copy of the target is in the pool, if the batch needs one.
    fn filter_backdrop(&mut self, recorder: &mut Recorder, batch: &Batch) -> Option<usize> {
        let Some(BatchTexture::Backdrop(index)) = batch.texture else {
            return None;
        };
        let backdrop = &self.plan.backdrops[index as usize];
        let (width, height) = (backdrop.area.width(), backdrop.area.height());
        let max = self.device.limits().max_texture_dimension_2d;
        let size = texture_size(width as u32, height as u32, max);
        let pipeline = self.pipeline;
        let layout = pipeline.images.layout();
        let input = self
            .pool
            .acquire(self.device, layout, pipeline.format, size);
        let origin = Some(wgpu::Origin3d::ZERO);
        self.copy(
            recorder,
            backdrop.area,
            &self.pool.get(input).texture,
            origin,
        );
        let range = &backdrop.filters;
        Some(pipeline.filter(self.device, recorder, self.pool, self.plan, range, input))
    }

    fn bind_group(
        &self,
        texture: Option<BatchTexture>,
        filtered: Option<usize>,
    ) -> &wgpu::BindGroup {
        let images = &self.pipeline.images;
        let slot = match texture {
            None => None,
            Some(BatchTexture::Image(index)) => {
                return images.bind_group(Some(&self.plan.images[index as usize]));
            }
            Some(BatchTexture::Layer(index)) => Some(self.slots[index as usize]),
            Some(BatchTexture::Backdrop(_)) => filtered,
        };
        match slot {
            Some(slot) => &self.pool.get(slot).bind_group,
            None => images.bind_group(None),
        }
    }

    fn begin_pass<'e>(
        &self,
        recorder: &'e mut Recorder,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> wgpu::RenderPass<'e> {
        let mut pass = recorder.begin_pass("layer", &self.view, load);
        if let Some((width, height)) = self.size {
            pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
        }
        let pipeline = self.pipeline;
        pass.set_bind_group(0, &pipeline.bind_group, &[self.frame_offset]);
        pass.set_bind_group(2, &pipeline.backdrop.bind_group, &[]);
        pass.set_vertex_buffer(0, pipeline.instances.buffer().slice(..));
        pass
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, batch: &Batch, filtered: Option<usize>) {
        let pipeline = self.pipeline;
        pass.set_pipeline(pipeline.pipeline(batch.blend));
        let texture = self.bind_group(batch.texture, filtered);
        pass.set_bind_group(1, texture, &[]);
        pass.draw(0..6, batch.instances.clone());
    }

    /// Copies the given device pixels for `fs_backdrop`, which finds them at the same
    /// place.
    fn copy_backdrop(&self, recorder: &mut Recorder, bounds: Rect) {
        let area = bounds.round_out();
        self.copy(recorder, area, &self.pipeline.backdrop.texture, None);
    }

    /// Copies whole device pixels to `origin`, or to the same place if there is none.
    fn copy(
        &self,
        recorder: &mut Recorder,
        area: Rect,
        to: &wgpu::Texture,
        origin: Option<wgpu::Origin3d>,
    ) {
        let region = self.layer.region;
        // Layers can be cut off if they are too large.
        let area = area.intersection(region);
        if area.is_empty() {
            return;
        }
        let place = wgpu::Origin3d {
            x: (area.left - region.left) as u32,
            y: (area.top - region.top) as u32,
            z: 0,
        };
        recorder.encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                origin: place,
                ..self.texture.as_image_copy()
            },
            wgpu::TexelCopyTextureInfo {
                origin: origin.unwrap_or(place),
                ..to.as_image_copy()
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

pub(crate) fn to_wgpu(color: Color) -> wgpu::Color {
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
