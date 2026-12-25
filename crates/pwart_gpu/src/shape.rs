use bytemuck::{bytes_of, cast_slice};
use pwart_core::BlendMode;

use crate::{
    Error,
    buffer::GrowBuffer,
    plan::{Instance, Plan},
};

/// Draws rects from a `Plan`. Rrects, borders and gradients join in M2.
pub(crate) struct ShapePipeline {
    src_over: wgpu::RenderPipeline,
    plus: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    frame: wgpu::Buffer,
    transforms: GrowBuffer,
    paints: GrowBuffer,
    instances: GrowBuffer,
}

impl ShapePipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shape"),
            entries: &[
                layout_entry(0, wgpu::BufferBindingType::Uniform),
                layout_entry(1, wgpu::BufferBindingType::Storage { read_only: true }),
                layout_entry(2, wgpu::BufferBindingType::Storage { read_only: true }),
            ],
        });
        let frame = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame uniforms"),
            size: size_of::<[f32; 2]>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let transforms = GrowBuffer::new(device, "transforms", wgpu::BufferUsages::STORAGE);
        let paints = GrowBuffer::new(device, "paints", wgpu::BufferUsages::STORAGE);
        let instances = GrowBuffer::new(device, "instances", wgpu::BufferUsages::VERTEX);

        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/shape.wgsl"));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shape"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |blend| create_pipeline(device, &shader, &pipeline_layout, format, blend);
        Self {
            src_over: pipeline(BlendMode::SrcOver),
            plus: pipeline(BlendMode::Plus),
            bind_group: create_bind_group(device, &layout, &frame, &transforms, &paints),
            layout,
            frame,
            transforms,
            paints,
            instances,
        }
    }

    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        plan: &Plan,
        viewport: [f32; 2],
    ) -> Result<(), Error> {
        let transforms: &[u8] = cast_slice(&plan.transforms);
        let paints: &[u8] = cast_slice(&plan.paints);
        let instances: &[u8] = cast_slice(&plan.instances);

        // Not short-circuiting: both buffers need the room.
        let replaced = self.transforms.reserve(device, transforms.len())?
            | self.paints.reserve(device, paints.len())?;
        // Rebuilt before anything else can fail, so it never points at old buffers.
        if replaced {
            self.bind_group = create_bind_group(
                device,
                &self.layout,
                &self.frame,
                &self.transforms,
                &self.paints,
            );
        }
        self.instances.reserve(device, instances.len())?;

        queue.write_buffer(&self.frame, 0, bytes_of(&viewport));
        queue.write_buffer(self.transforms.buffer(), 0, transforms);
        queue.write_buffer(self.paints.buffer(), 0, paints);
        queue.write_buffer(self.instances.buffer(), 0, instances);
        Ok(())
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, plan: &Plan) {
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
            pass.draw(0..6, batch.instances.clone());
        }
    }
}

fn layout_entry(binding: u32, ty: wgpu::BufferBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn bind_entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

fn create_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
    transforms: &GrowBuffer,
    paints: &GrowBuffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("shape"),
        layout,
        entries: &[
            bind_entry(0, frame),
            bind_entry(1, transforms.buffer()),
            bind_entry(2, paints.buffer()),
        ],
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
                attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Uint32, 2 => Uint32],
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
