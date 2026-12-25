use crate::{
    Error,
    buffer::GrowBuffer,
    filters::{FilterKind, FilterPass, FilterSource, GpuFilter},
    layers::{LayerPool, texture_size},
};

/// Blurs are not rounded to 8 bits between passes, or smooth shadows would get
/// visible steps.
pub(crate) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Runs the passes of `Plan::filter_passes`.
pub(crate) struct FilterPipeline {
    /// In the order of `FilterKind::ALL`.
    pipelines: [wgpu::RenderPipeline; 5],
    layout: wgpu::BindGroupLayout,
    image_layout: wgpu::BindGroupLayout,
    /// One `GpuFilter` per pass, selected by a dynamic offset.
    params: GrowBuffer,
    bind_group: wgpu::BindGroup,
    /// Bytes from one `GpuFilter` to the next.
    stride: usize,
}

impl FilterPipeline {
    pub fn new(device: &wgpu::Device, image_layout: &wgpu::BindGroupLayout) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("filter"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/filter.wgsl"));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("filter"),
            bind_group_layouts: &[Some(&layout), Some(image_layout), Some(image_layout)],
            immediate_size: 0,
        });
        let params = GrowBuffer::new(device, "filters", wgpu::BufferUsages::UNIFORM);
        let alignment = device.limits().min_uniform_buffer_offset_alignment as usize;
        Self {
            pipelines: FilterKind::ALL
                .map(|kind| create_pipeline(device, &shader, &pipeline_layout, kind)),
            bind_group: create_bind_group(device, &layout, &params),
            layout,
            image_layout: image_layout.clone(),
            params,
            stride: size_of::<GpuFilter>().next_multiple_of(alignment),
        }
    }

    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        passes: &[FilterPass],
    ) -> Result<(), Error> {
        let mut bytes = vec![0; self.stride * passes.len()];
        for (slot, pass) in bytes.chunks_exact_mut(self.stride).zip(passes) {
            let params = bytemuck::bytes_of(&pass.params);
            slot[..params.len()].copy_from_slice(params);
        }
        if self.params.reserve(device, bytes.len())? {
            self.bind_group = create_bind_group(device, &self.layout, &self.params);
        }
        queue.write_buffer(self.params.buffer(), 0, &bytes);
        Ok(())
    }

    /// Records a chain of passes: those in `range`, which only read `input` and
    /// each other. Returns where the last result is in the pool. The input still
    /// belongs to the caller.
    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pool: &mut LayerPool,
        passes: &[FilterPass],
        range: std::ops::Range<usize>,
        input: usize,
    ) -> usize {
        let first = range.start;
        // Index into the pool, for each pass so far.
        let mut results: Vec<usize> = Vec::new();
        for index in range.clone() {
            let pass = &passes[index];
            let max = device.limits().max_texture_dimension_2d;
            let size = texture_size(pass.size.0, pass.size.1, max);
            let result = pool.acquire(device, &self.image_layout, FORMAT, size);
            let slot = |source| match source {
                FilterSource::Input => input,
                FilterSource::Pass(i) => results[i - first],
            };
            let source = slot(pass.source);
            self.record(
                encoder,
                pass,
                (index * self.stride) as u32,
                [source, pass.second.map_or(source, slot)].map(|i| &pool.get(i).bind_group),
                &pool.get(result).view,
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
        results.pop().unwrap_or(input)
    }

    fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pass: &FilterPass,
        offset: u32,
        sources: [&wgpu::BindGroup; 2],
        view: &wgpu::TextureView,
    ) {
        let mut recording = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("filter"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // Every pixel that matters is about to be written.
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        let (width, height) = pass.size;
        // The texture is usually larger than the result.
        recording.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
        recording.set_scissor_rect(0, 0, width, height);
        recording.set_pipeline(&self.pipelines[pass.kind as usize]);
        recording.set_bind_group(0, &self.bind_group, &[offset]);
        for (index, source) in (1..).zip(sources) {
            recording.set_bind_group(index, source, &[]);
        }
        recording.draw(0..3, 0..1);
    }
}

fn create_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    params: &GrowBuffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("filter"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: params.buffer(),
                offset: 0,
                // One of them. The dynamic offset says which.
                size: wgpu::BufferSize::new(size_of::<GpuFilter>() as u64),
            }),
        }],
    })
}

fn create_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    kind: FilterKind,
) -> wgpu::RenderPipeline {
    let label = format!("filter {kind:?}");
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(&label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(match kind {
                FilterKind::Downsample => "fs_downsample",
                FilterKind::Blur => "fs_blur",
                FilterKind::Upsample => "fs_upsample",
                FilterKind::Shadow => "fs_shadow",
                FilterKind::ColorMatrix => "fs_color_matrix",
            }),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
