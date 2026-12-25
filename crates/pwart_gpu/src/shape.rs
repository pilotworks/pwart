use bytemuck::{bytes_of, cast_slice};
use pwart_core::{BlendMode, Paint, Picture};

use crate::{
    Error,
    buffer::GrowBuffer,
    images::ImageCache,
    plan::{Instance, Plan, image_of},
};

/// Number of storage buffers, bound after the frame uniforms.
const TABLES: usize = 5;

/// Draws everything in a `Plan`.
pub(crate) struct ShapePipeline {
    src_over: wgpu::RenderPipeline,
    plus: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    frame: wgpu::Buffer,
    /// In binding order: transforms, paints, stops, rrects, clips.
    tables: [GrowBuffer; TABLES],
    instances: GrowBuffer,
    images: ImageCache,
}

impl ShapePipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let storage = wgpu::BufferBindingType::Storage { read_only: true };
        let entries: [_; TABLES + 1] = std::array::from_fn(|i| {
            let ty = if i == 0 {
                wgpu::BufferBindingType::Uniform
            } else {
                storage
            };
            layout_entry(i as u32, ty)
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shape"),
            entries: &entries,
        });
        let frame = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame uniforms"),
            size: size_of::<[f32; 2]>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let tables = ["transforms", "paints", "gradient stops", "rrects", "clips"]
            .map(|label| GrowBuffer::new(device, label, wgpu::BufferUsages::STORAGE));
        let instances = GrowBuffer::new(device, "instances", wgpu::BufferUsages::VERTEX);
        let images = ImageCache::new(device);

        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/shape.wgsl"));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shape"),
            bind_group_layouts: &[Some(&layout), Some(images.layout())],
            immediate_size: 0,
        });
        let pipeline = |blend| create_pipeline(device, &shader, &pipeline_layout, format, blend);
        Self {
            src_over: pipeline(BlendMode::SrcOver),
            plus: pipeline(BlendMode::Plus),
            bind_group: create_bind_group(device, &layout, &frame, &tables),
            layout,
            frame,
            tables,
            instances,
            images,
        }
    }

    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        plan: &Plan,
        paints: &[Paint],
        viewport: [f32; 2],
    ) -> Result<(), Error> {
        self.images.evict_dropped();
        for batch in &plan.batches {
            if let Some(image) = batch.image.and_then(|id| image_of(paints, id)) {
                self.images.ensure(device, queue, image)?;
            }
        }

        let contents: [&[u8]; TABLES] = [
            cast_slice(&plan.transforms),
            cast_slice(&plan.paints),
            cast_slice(&plan.stops),
            cast_slice(&plan.rrects),
            cast_slice(&plan.clips),
        ];
        let mut replaced = false;
        let mut result = Ok(());
        for (table, bytes) in self.tables.iter_mut().zip(contents) {
            match table.reserve(device, bytes.len()) {
                Ok(grown) => replaced |= grown,
                Err(e) => result = Err(e),
            }
        }
        // Even after an error, so the bind group never points at old buffers.
        if replaced {
            self.bind_group = create_bind_group(device, &self.layout, &self.frame, &self.tables);
        }
        result?;
        let instances: &[u8] = cast_slice(&plan.instances);
        self.instances.reserve(device, instances.len())?;

        queue.write_buffer(&self.frame, 0, bytes_of(&viewport));
        for (table, bytes) in self.tables.iter().zip(contents) {
            queue.write_buffer(table.buffer(), 0, bytes);
        }
        queue.write_buffer(self.instances.buffer(), 0, instances);
        Ok(())
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, plan: &Plan, picture: &Picture) {
        if plan.batches.is_empty() {
            return;
        }
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.instances.buffer().slice(..));
        for batch in &plan.batches {
            pass.set_pipeline(match batch.blend {
                BlendMode::SrcOver => &self.src_over,
                BlendMode::Plus => &self.plus,
            });
            let image = batch.image.and_then(|id| image_of(picture.paints(), id));
            pass.set_bind_group(1, self.images.bind_group(image), &[]);
            pass.draw(0..6, batch.instances.clone());
        }
    }

    #[cfg(test)]
    pub fn cached_images(&self) -> usize {
        self.images.len()
    }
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
    frame: &wgpu::Buffer,
    tables: &[GrowBuffer; TABLES],
) -> wgpu::BindGroup {
    let entries: [_; TABLES + 1] = std::array::from_fn(|i| {
        let buffer = if i == 0 {
            frame
        } else {
            tables[i - 1].buffer()
        };
        wgpu::BindGroupEntry {
            binding: i as u32,
            resource: buffer.as_entire_binding(),
        }
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("shape"),
        layout,
        entries: &entries,
    })
}

fn blend_state(blend: BlendMode) -> wgpu::BlendState {
    let dst_factor = match blend {
        BlendMode::SrcOver => wgpu::BlendFactor::OneMinusSrcAlpha,
        BlendMode::Plus => wgpu::BlendFactor::One,
    };
    let component = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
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
    blend: BlendMode,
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
            entry_point: Some("fs_main"),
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
