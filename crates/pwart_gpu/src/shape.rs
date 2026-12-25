use std::ops::Range;

use bytemuck::cast_slice;
use pwart_core::{BlendMode, Color, Rect};
use pwart_hal::{
    Attribute, Backend, Binding, Blend, BlendFactor, BufferUsage, Extent, Load, PipelineDescriptor,
    Place, RenderPass, Resource, ShaderSource, Texture, TextureFormat,
};

use crate::{
    Error,
    atlas::Atlas,
    buffer::GrowBuffer,
    compute::CoveragePipeline,
    filter_pipeline::FilterPipeline,
    images::ImageCache,
    layers::{Backdrop, LayerPool, texture_size},
    plan::{Batch, BatchBlend, BatchTexture, Caches, LayerPlan, Plan, Start},
    recorder::Recorder,
};

/// Number of storage buffers, bound after the frame uniforms.
const TABLES: usize = 7;

/// Size of `struct Frame` in the shader.
const FRAME_SIZE: u64 = size_of::<[f32; 4]>() as u64;

/// The fields of `Instance`.
const INSTANCE: [Attribute; 4] = [
    Attribute::Float32x4,
    Attribute::Float32x4,
    Attribute::Uint32x4,
    Attribute::Uint32,
];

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
pub(crate) struct Target<'a, B: Backend> {
    pub texture: &'a B::Texture,
    /// `None` keeps the previous content.
    pub clear: Option<Color>,
}

/// Draws everything in a `Plan`.
pub(crate) struct ShapePipeline<B: Backend> {
    /// One for each of `FIXED_MODES`.
    fixed: [B::Pipeline; 6],
    /// For all other modes.
    backdrop_pipeline: B::Pipeline,
    layout: B::BindGroupLayout,
    bind_group: B::BindGroup,
    /// One `Frame` per layer, selected by an offset.
    frames: GrowBuffer<B>,
    /// In binding order: transforms, paints, stops, rrects, clips, masks,
    /// shadows.
    tables: [GrowBuffer<B>; TABLES],
    instances: GrowBuffer<B>,
    images: ImageCache<B>,
    /// In binding order: masks, small images.
    atlases: [Atlas<B>; 2],
    /// `None` if the backend has no compute shaders.
    coverage: Option<CoveragePipeline<B>>,
    layers: LayerPool<B>,
    filters: FilterPipeline<B>,
    format: TextureFormat,
    backdrop: Backdrop<B>,
}

impl<B: Backend> ShapePipeline<B> {
    pub fn new(gpu: &B, format: TextureFormat) -> Self {
        // In the order of the binding numbers in the shader.
        let mut bindings = vec![Binding::Uniform];
        bindings.extend([Binding::Storage; TABLES]);
        bindings.extend([Binding::TextureArray; 2]);
        let layout = gpu.create_bind_group_layout("shape", &bindings);
        let frames = GrowBuffer::new(gpu, "layer uniforms", BufferUsage::Uniform);
        let tables = [
            "transforms",
            "paints",
            "gradient stops",
            "rrects",
            "clips",
            "masks",
            "shadows",
        ]
        .map(|label| GrowBuffer::new(gpu, label, BufferUsage::Storage));
        let instances = GrowBuffer::new(gpu, "instances", BufferUsage::Vertex);
        let images = ImageCache::new(gpu);
        let atlases = [
            Atlas::new(gpu, "mask atlas", TextureFormat::R8Unorm),
            Atlas::new(gpu, "small image atlas", TextureFormat::Rgba8Unorm),
        ];

        let shader = gpu.create_shader(&ShaderSource {
            label: "shape",
            wgsl: include_str!("shaders/shape.wgsl"),
        });
        let layouts = [&layout, images.layout(), images.layout()];
        let pipeline = |blend| create_pipeline(gpu, &shader, &layouts, format, blend);
        Self {
            fixed: FIXED_MODES.map(|mode| pipeline(BatchBlend::Fixed(mode))),
            backdrop_pipeline: pipeline(BatchBlend::Backdrop),
            layers: LayerPool::new(),
            filters: FilterPipeline::new(gpu, images.layout()),
            format,
            backdrop: Backdrop::new(gpu, images.layout(), format),
            bind_group: create_bind_group(gpu, &layout, &frames, &tables, &atlases),
            layout,
            frames,
            tables,
            instances,
            images,
            atlases,
            coverage: gpu
                .capabilities()
                .has_compute
                .then(|| CoveragePipeline::new(gpu)),
        }
    }

    pub fn upload(
        &mut self,
        gpu: &B,
        plan: &Plan,
        caches: &mut Caches,
        target_size: (u32, u32),
    ) -> Result<u64, Error> {
        self.images.evict_dropped();
        let mut uploaded = 0;
        for image in &plan.images {
            uploaded += self.images.ensure(gpu, image)?;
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
        let (mut replaced, jobs) = mask_atlas.sync(gpu, &mut caches.masks.slots);
        replaced |= image_atlas.sync(gpu, &mut caches.small_images).0;

        // One per layer, as far apart as dynamic offsets have to be.
        let limits = gpu.capabilities();
        let stride = limits.uniform_alignment as usize;
        let target_id = plan.layers.last().map(|layer| layer.id);
        let mut frames = vec![0; stride * plan.layers.len()];
        for (index, layer) in plan.layers.iter().enumerate() {
            let (width, height) = if Some(layer.id) == target_id {
                target_size
            } else {
                layer_size(layer, limits.max_texture_size)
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
        match self.frames.reserve(gpu, frames.len()) {
            Ok(grown) => replaced |= grown,
            Err(e) => result = Err(e),
        }
        for (table, bytes) in self.tables.iter_mut().zip(contents) {
            match table.reserve(gpu, bytes.len()) {
                Ok(grown) => replaced |= grown,
                Err(e) => result = Err(e),
            }
        }
        // Even after an error, so the bind group never points at old buffers.
        if replaced {
            self.bind_group =
                create_bind_group(gpu, &self.layout, &self.frames, &self.tables, &self.atlases);
        }
        if let Some(coverage) = &mut self.coverage {
            match coverage.run(gpu, &jobs, self.atlases[0].texture()) {
                Ok(bytes) => uploaded += bytes,
                Err(e) => {
                    // The atlas has places for masks that were never made.
                    caches.masks.slots.reset();
                    result = Err(e);
                }
            }
        }
        result?;
        let instances: &[u8] = cast_slice(&plan.instances);
        self.instances.reserve(gpu, instances.len())?;
        self.filters.upload(gpu, &plan.filter_passes)?;

        self.frames.write(gpu, &frames);
        for (table, bytes) in self.tables.iter().zip(contents) {
            table.write(gpu, bytes);
        }
        self.instances.write(gpu, instances);
        let tables = contents.iter().map(|bytes| bytes.len()).sum::<usize>();
        Ok(uploaded + (frames.len() + tables + instances.len()) as u64)
    }

    /// Records everything, layer by layer.
    ///
    /// `upload` must have been called with the same plan.
    pub fn encode(
        &mut self,
        gpu: &B,
        recorder: &mut Recorder<B>,
        plan: &Plan,
        target: &Target<'_, B>,
    ) {
        let limits = gpu.capabilities();
        // Drawing changes the pool, but nothing else.
        let mut pool = std::mem::replace(&mut self.layers, LayerPool::new());
        // Index into the pool, for each layer that was begun. `usize::MAX` for others.
        let mut slots = vec![usize::MAX; plan.layer_count as usize];
        let target_id = plan.layers.last().map(|layer| layer.id);
        for (index, layer) in plan.layers.iter().enumerate() {
            let is_target = Some(layer.id) == target_id;
            let size = layer_size(layer, limits.max_texture_size);
            let texture = if is_target {
                target.texture.clone()
            } else {
                let slot = &mut slots[layer.id as usize];
                if *slot == usize::MAX {
                    *slot = pool.acquire(gpu, self.images.layout(), self.format, size);
                }
                pool.get(*slot).texture.clone()
            };
            let mut batches = layer.batches.iter().map(|i| &plan.batches[*i as usize]);
            if batches.any(|batch| batch.blend == BatchBlend::Backdrop) {
                let (width, height) = (texture.width(), texture.height());
                self.backdrop
                    .reserve(gpu, self.images.layout(), width, height);
            }
            let offset = index as u32 * limits.uniform_alignment;
            let mut recording = LayerRecording {
                pipeline: self,
                gpu,
                pool: &mut pool,
                plan,
                layer,
                frame_offset: offset,
                slots: &slots,
                size: (!is_target).then_some(size),
                texture,
            };
            let load = match (layer.starts_with, target.clear) {
                (Start::Transparent, _) => Load::Clear([0.0; 4]),
                (Start::Target, Some(color)) => Load::Clear(stored(color)),
                (Start::Target, None) | (Start::EarlierParts, _) => Load::Keep,
            };
            recording.record(recorder, load);
            for child in &layer.children {
                pool.release(slots[*child as usize]);
            }
            if layer.is_last && !is_target {
                let slot = slots[layer.id as usize];
                slots[layer.id as usize] =
                    self.filter(gpu, recorder, &mut pool, plan, &layer.filters, slot);
            }
        }
        pool.end_frame();
        self.layers = pool;
    }

    /// Applies filters to a texture of the pool, and gives it back. Returns the one
    /// with the result.
    fn filter(
        &self,
        gpu: &B,
        recorder: &mut Recorder<B>,
        pool: &mut LayerPool<B>,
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
            .encode(gpu, recorder, pool, passes, range.clone(), input);
        pool.release(input);
        result
    }

    fn pipeline(&self, blend: BatchBlend) -> &B::Pipeline {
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
struct LayerRecording<'a, B: Backend> {
    pipeline: &'a ShapePipeline<B>,
    gpu: &'a B,
    pool: &'a mut LayerPool<B>,
    plan: &'a Plan,
    layer: &'a LayerPlan,
    frame_offset: u32,
    /// Index into the pool, by the id of a layer.
    slots: &'a [usize],
    /// Of the layer, if its texture may be larger.
    size: Option<(u32, u32)>,
    texture: B::Texture,
}

impl<B: Backend> LayerRecording<'_, B> {
    /// A new pass begins wherever the target has to be copied.
    fn record(&mut self, recorder: &mut Recorder<B>, first: Load) {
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
            load = Load::Keep;
            let Some(batch) = batches.next() else {
                return;
            };
            self.copy_backdrop(recorder, batch.bounds);
            waiting = Some((batch, self.filter_backdrop(recorder, batch)));
        }
    }

    /// Where the filtered copy of the target is in the pool, if the batch needs one.
    fn filter_backdrop(&mut self, recorder: &mut Recorder<B>, batch: &Batch) -> Option<usize> {
        let Some(BatchTexture::Backdrop(index)) = batch.texture else {
            return None;
        };
        let backdrop = &self.plan.backdrops[index as usize];
        let (width, height) = (backdrop.area.width(), backdrop.area.height());
        let max = self.gpu.capabilities().max_texture_size;
        let size = texture_size(width as u32, height as u32, max);
        let pipeline = self.pipeline;
        let layout = pipeline.images.layout();
        let input = self.pool.acquire(self.gpu, layout, pipeline.format, size);
        let origin = Some(Place::default());
        self.copy(
            recorder,
            backdrop.area,
            &self.pool.get(input).texture,
            origin,
        );
        let range = &backdrop.filters;
        Some(pipeline.filter(self.gpu, recorder, self.pool, self.plan, range, input))
    }

    fn bind_group(&self, texture: Option<BatchTexture>, filtered: Option<usize>) -> &B::BindGroup {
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

    fn begin_pass<'e>(&self, recorder: &'e mut Recorder<B>, load: Load) -> B::Pass<'e> {
        let mut pass = recorder.begin_pass("layer", &self.texture, load);
        if let Some((width, height)) = self.size {
            pass.set_viewport(width, height);
        }
        let pipeline = self.pipeline;
        pass.set_bind_group(0, &pipeline.bind_group, self.frame_offset);
        pass.set_bind_group(2, &pipeline.backdrop.bind_group, 0);
        pass.set_instance_buffer(pipeline.instances.buffer());
        pass
    }

    fn draw(&self, pass: &mut B::Pass<'_>, batch: &Batch, filtered: Option<usize>) {
        let pipeline = self.pipeline;
        pass.set_pipeline(pipeline.pipeline(batch.blend));
        let texture = self.bind_group(batch.texture, filtered);
        pass.set_bind_group(1, texture, 0);
        pass.draw(6, batch.instances.clone());
    }

    /// Copies the given device pixels for `fs_backdrop`, which finds them at the same
    /// place.
    fn copy_backdrop(&self, recorder: &mut Recorder<B>, bounds: Rect) {
        let area = bounds.round_out();
        self.copy(recorder, area, &self.pipeline.backdrop.texture, None);
    }

    /// Copies whole device pixels to `origin`, or to the same place if there is none.
    fn copy(&self, recorder: &mut Recorder<B>, area: Rect, to: &B::Texture, origin: Option<Place>) {
        let region = self.layer.region;
        // Layers can be cut off if they are too large.
        let area = area.intersection(region);
        if area.is_empty() {
            return;
        }
        let place = Place {
            x: (area.left - region.left) as u32,
            y: (area.top - region.top) as u32,
            layer: 0,
        };
        recorder.copy_texture(
            (&self.texture, place),
            (to, origin.unwrap_or(place)),
            Extent {
                width: area.width() as u32,
                height: area.height() as u32,
                layers: 1,
            },
        );
    }
}

fn layer_size(layer: &LayerPlan, max: u32) -> (u32, u32) {
    let region = layer.region;
    texture_size(region.width() as u32, region.height() as u32, max)
}

/// The color as it is in a target.
pub(crate) fn stored(color: Color) -> [f64; 4] {
    color.premultiplied().map(f64::from)
}

fn create_bind_group<B: Backend>(
    gpu: &B,
    layout: &B::BindGroupLayout,
    frames: &GrowBuffer<B>,
    tables: &[GrowBuffer<B>; TABLES],
    atlases: &[Atlas<B>; 2],
) -> B::BindGroup {
    // One of the frames. The offset says which.
    let mut resources = vec![Resource::Uniform(frames.buffer(), FRAME_SIZE)];
    resources.extend(tables.iter().map(|table| Resource::Storage(table.buffer())));
    resources.extend(
        atlases
            .iter()
            .map(|atlas| Resource::Texture(atlas.texture())),
    );
    gpu.create_bind_group("shape", layout, &resources)
}

/// `Fa` and `Fb` of the specification, for premultiplied colors.
fn blend_factors(blend: BatchBlend) -> Option<Blend> {
    use BlendFactor::{One, OneMinusSourceAlpha, OneMinusTargetAlpha, TargetAlpha, Zero};
    let (source, target) = match blend {
        // The shader has done everything.
        BatchBlend::Backdrop => return None,
        BatchBlend::Fixed(BlendMode::DstOver) => (OneMinusTargetAlpha, One),
        BatchBlend::Fixed(BlendMode::DstOut) => (Zero, OneMinusSourceAlpha),
        BatchBlend::Fixed(BlendMode::SrcAtop) => (TargetAlpha, OneMinusSourceAlpha),
        BatchBlend::Fixed(BlendMode::Xor) => (OneMinusTargetAlpha, OneMinusSourceAlpha),
        BatchBlend::Fixed(BlendMode::Plus) => (One, One),
        BatchBlend::Fixed(_) => (One, OneMinusSourceAlpha),
    };
    Some(Blend { source, target })
}

fn create_pipeline<B: Backend>(
    gpu: &B,
    shader: &B::Shader,
    layouts: &[&B::BindGroupLayout],
    format: TextureFormat,
    blend: BatchBlend,
) -> B::Pipeline {
    gpu.create_pipeline(&PipelineDescriptor {
        label: &format!("shape {blend:?}"),
        shader,
        vertex_entry: "vs_main",
        fragment_entry: match blend {
            BatchBlend::Fixed(_) => "fs_main",
            BatchBlend::Backdrop => "fs_backdrop",
        },
        layouts,
        attributes: &INSTANCE,
        target_format: format,
        blend: blend_factors(blend),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Instance;

    #[test]
    fn attributes_cover_the_whole_instance() {
        let size: u64 = INSTANCE.iter().map(|attribute| attribute.size()).sum();
        assert_eq!(size, size_of::<Instance>() as u64);
    }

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
