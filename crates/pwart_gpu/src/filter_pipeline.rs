use pwart_hal::{
    Backend, Binding, BufferUsage, Load, OutOfMemory, PipelineDescriptor, RenderPass, Resource,
    ShaderSource, TextureFormat,
};

use crate::{
    Error,
    buffer::GrowBuffer,
    filters::{FilterKind, FilterPass, FilterSource, GpuFilter},
    layers::{LayerPool, texture_size},
    recorder::Recorder,
};

/// Blurs are not rounded to 8 bits between passes, or smooth shadows would get
/// visible steps.
pub(crate) const FORMAT: TextureFormat = TextureFormat::Rgba16Float;

/// Runs the passes of `Plan::filter_passes`.
pub(crate) struct FilterPipeline<B: Backend> {
    /// In the order of `FilterKind::ALL`.
    pipelines: [B::Pipeline; 6],
    layout: B::BindGroupLayout,
    image_layout: B::BindGroupLayout,
    /// One `GpuFilter` per pass, selected by an offset.
    params: GrowBuffer<B>,
    bind_group: B::BindGroup,
    /// Bytes from one `GpuFilter` to the next.
    stride: usize,
}

impl<B: Backend> FilterPipeline<B> {
    pub fn new(gpu: &B, image_layout: &B::BindGroupLayout) -> Result<Self, OutOfMemory> {
        let layout = gpu.create_bind_group_layout("filter", &[Binding::Uniform]);
        let shader = gpu.create_shader(&ShaderSource {
            label: "filter",
            wgsl: include_str!("shaders/filter.wgsl"),
        });
        let layouts = [&layout, image_layout, image_layout];
        let params = GrowBuffer::new(gpu, "filters", BufferUsage::Uniform)?;
        let alignment = gpu.capabilities().uniform_alignment as usize;
        Ok(Self {
            pipelines: FilterKind::ALL.map(|kind| {
                gpu.create_pipeline(&PipelineDescriptor {
                    label: &format!("filter {kind:?}"),
                    shader: &shader,
                    vertex_entry: "vs_main",
                    fragment_entry: match kind {
                        FilterKind::Downsample => "fs_downsample",
                        FilterKind::Halve => "fs_halve",
                        FilterKind::Blur => "fs_blur",
                        FilterKind::Upsample => "fs_upsample",
                        FilterKind::Shadow => "fs_shadow",
                        FilterKind::ColorMatrix => "fs_color_matrix",
                    },
                    layouts: &layouts,
                    attributes: &[],
                    target_format: FORMAT,
                    blend: None,
                })
            }),
            bind_group: create_bind_group(gpu, &layout, &params),
            layout,
            image_layout: image_layout.clone(),
            params,
            stride: size_of::<GpuFilter>().next_multiple_of(alignment),
        })
    }

    pub fn free_memory(&mut self, gpu: &B) {
        self.params.shrink(gpu);
        self.bind_group = create_bind_group(gpu, &self.layout, &self.params);
    }

    pub fn upload(&mut self, gpu: &B, passes: &[FilterPass]) -> Result<(), Error> {
        let mut bytes = vec![0; self.stride * passes.len()];
        for (slot, pass) in bytes.chunks_exact_mut(self.stride).zip(passes) {
            let params = bytemuck::bytes_of(&pass.params);
            slot[..params.len()].copy_from_slice(params);
        }
        if self.params.reserve(gpu, bytes.len())? {
            self.bind_group = create_bind_group(gpu, &self.layout, &self.params);
        }
        self.params.write(gpu, &bytes);
        Ok(())
    }

    /// Records a chain of passes: those in `range`, which only read `input` and
    /// each other. Returns where the last result is in the pool. The input still
    /// belongs to the caller.
    pub fn encode(
        &self,
        gpu: &B,
        recorder: &mut Recorder<B>,
        pool: &mut LayerPool<B>,
        passes: &[FilterPass],
        range: std::ops::Range<usize>,
        input: usize,
    ) -> Result<usize, OutOfMemory> {
        let first = range.start;
        // Index into the pool, for each pass so far.
        let mut results: Vec<usize> = Vec::new();
        for index in range.clone() {
            let pass = &passes[index];
            let max = gpu.capabilities().max_texture_size;
            let size = texture_size(pass.size.0, pass.size.1, max);
            let result = pool.acquire(gpu, &self.image_layout, FORMAT, size)?;
            let slot = |source| match source {
                FilterSource::Input => input,
                FilterSource::Pass(i) => results[i - first],
            };
            let source = slot(pass.source);
            self.record(
                recorder,
                pass,
                (index * self.stride) as u32,
                [source, pass.second.map_or(source, slot)].map(|i| &pool.get(i).bind_group),
                &pool.get(result).texture,
            );
            results.push(result);

            // Give back what no later pass reads.
            for read in [Some(pass.source), pass.second].into_iter().flatten() {
                let is_needed = passes[index + 1..range.end]
                    .iter()
                    .any(|later| later.source == read || later.second == Some(read));
                if let (FilterSource::Pass(i), false) = (read, is_needed) {
                    pool.release(results[i - first]);
                }
            }
        }
        Ok(results.pop().unwrap_or(input))
    }

    fn record(
        &self,
        recorder: &mut Recorder<B>,
        pass: &FilterPass,
        offset: u32,
        sources: [&B::BindGroup; 2],
        target: &B::Texture,
    ) {
        // Every pixel that matters is about to be written.
        let mut recording = recorder.begin_pass("filter", target, Load::Clear([0.0; 4]));
        let (width, height) = pass.size;
        // The texture is usually larger than the result.
        recording.set_viewport(width, height);
        recording.set_pipeline(&self.pipelines[pass.kind as usize]);
        recording.set_bind_group(0, &self.bind_group, offset);
        for (index, source) in (1..).zip(sources) {
            recording.set_bind_group(index, source, 0);
        }
        recording.draw(3, 0..1);
    }
}

fn create_bind_group<B: Backend>(
    gpu: &B,
    layout: &B::BindGroupLayout,
    params: &GrowBuffer<B>,
) -> B::BindGroup {
    // One of them. The offset says which.
    let size = size_of::<GpuFilter>() as u64;
    gpu.create_bind_group(
        "filter",
        layout,
        &[Resource::Uniform(params.buffer(), size)],
    )
}
