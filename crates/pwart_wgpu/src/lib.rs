//! Backend on top of `wgpu`. The only one that runs in browsers, and a way to every
//! platform that has no backend of its own yet.
#![forbid(unsafe_code)]

mod context;
mod timer;

use std::{
    ops::Range,
    pin::pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    task::{Context, Poll, Waker},
    time::Duration,
};

use pwart_hal::{
    Attribute, Backend, BackendError, Binding, Blend, BlendFactor, BufferUsage, Capabilities,
    ComputePipelineDescriptor, Extent, Load, OutOfMemory, PipelineDescriptor, Place, RenderPass,
    Resource, ShaderSource, Texture, TextureDescriptor, TextureFormat,
};

pub use context::{ContextError, WgpuContext};
/// Re-exported so hosts always use the same `wgpu` version as the backend.
pub use wgpu;

use timer::GpuTimer;

/// Draws with a `wgpu` device that belongs to the host.
#[derive(Clone)]
pub struct WgpuBackend {
    device: wgpu::Device,
    queue: wgpu::Queue,
    is_lost: Arc<dyn Fn() -> bool + Send + Sync>,
    timer: Arc<Mutex<Option<GpuTimer>>>,
}

impl WgpuBackend {
    /// `is_lost` always returns false: only the host can register the callback of
    /// `wgpu`, because there can be only one. See [`WgpuContext`], which does that.
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        Self::with_loss_check(device, queue, Arc::new(|| false))
    }

    fn with_loss_check(
        device: wgpu::Device,
        queue: wgpu::Queue,
        is_lost: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        Self {
            device,
            queue,
            is_lost,
            timer: Arc::default(),
        }
    }

    /// By default, `wgpu` ends the program when memory runs out.
    fn if_memory_allows<T>(
        &self,
        create: impl FnOnce(&wgpu::Device) -> T,
    ) -> Result<T, OutOfMemory> {
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let created = create(&self.device);
        // Known at once, except in browsers. There, waiting is impossible.
        let mut result = pin!(scope.pop());
        match result
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(Some(_)) => Err(OutOfMemory),
            Poll::Ready(None) | Poll::Pending => Ok(created),
        }
    }

    fn timer(&self) -> MutexGuard<'_, Option<GpuTimer>> {
        // Only holds handles and numbers, so a panic elsewhere does no harm.
        self.timer.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A texture, and the view for drawing into it.
#[derive(Clone)]
pub struct WgpuTexture {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl From<wgpu::Texture> for WgpuTexture {
    /// For drawing into a texture of the host, such as that of a window.
    fn from(texture: wgpu::Texture) -> Self {
        Self {
            view: texture.create_view(&Default::default()),
            texture,
        }
    }
}

impl WgpuTexture {
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
}

impl Texture for WgpuTexture {
    fn width(&self) -> u32 {
        self.texture.width()
    }

    fn height(&self) -> u32 {
        self.texture.height()
    }

    fn layers(&self) -> u32 {
        self.texture.depth_or_array_layers()
    }

    fn format(&self) -> TextureFormat {
        match self.texture.format() {
            wgpu::TextureFormat::R8Unorm => TextureFormat::R8Unorm,
            wgpu::TextureFormat::Rgba8Unorm => TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Bgra8Unorm => TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba16Float => TextureFormat::Rgba16Float,
            wgpu::TextureFormat::Rgba8UnormSrgb => TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Bgra8UnormSrgb => TextureFormat::Bgra8UnormSrgb,
            other => panic!("pwart cannot draw into textures with the format {other:?}"),
        }
    }

    fn is_copyable(&self) -> bool {
        self.texture.usage().contains(wgpu::TextureUsages::COPY_SRC)
    }
}

/// Layout and whether it has a uniform buffer, whose offset has to be given.
#[derive(Clone)]
pub struct WgpuLayout {
    layout: wgpu::BindGroupLayout,
    has_uniform: bool,
}

pub struct WgpuBindGroup {
    group: wgpu::BindGroup,
    has_uniform: bool,
}

pub struct WgpuEncoder {
    encoder: wgpu::CommandEncoder,
    /// Where to note times, and the next free place there.
    queries: Option<(wgpu::QuerySet, u32)>,
}

pub struct WgpuPass<'e>(wgpu::RenderPass<'e>);

impl Backend for WgpuBackend {
    type Buffer = wgpu::Buffer;
    type Texture = WgpuTexture;
    type BindGroupLayout = WgpuLayout;
    type BindGroup = WgpuBindGroup;
    type Shader = wgpu::ShaderModule;
    type Pipeline = wgpu::RenderPipeline;
    type ComputePipeline = wgpu::ComputePipeline;
    type Encoder = WgpuEncoder;
    type Pass<'e> = WgpuPass<'e>;

    fn capabilities(&self) -> Capabilities {
        let limits = self.device.limits();
        Capabilities {
            max_texture_size: limits.max_texture_dimension_2d,
            max_texture_layers: limits.max_texture_array_layers,
            max_buffer_size: limits.max_buffer_size,
            max_storage_buffer_size: limits
                .max_buffer_size
                .min(limits.max_storage_buffer_binding_size),
            uniform_alignment: limits.min_uniform_buffer_offset_alignment,
            // Old devices behind OpenGL do not have it.
            has_compute: limits.max_compute_workgroups_per_dimension > 0,
        }
    }

    fn is_same_device(&self, other: &Self) -> bool {
        self.device == other.device
    }

    fn is_lost(&self) -> bool {
        (self.is_lost)()
    }

    fn create_buffer(
        &self,
        label: &str,
        usage: BufferUsage,
        size: u64,
    ) -> Result<wgpu::Buffer, OutOfMemory> {
        let usage = match usage {
            BufferUsage::Uniform => wgpu::BufferUsages::UNIFORM,
            BufferUsage::Storage => wgpu::BufferUsages::STORAGE,
            BufferUsage::Vertex => wgpu::BufferUsages::VERTEX,
            BufferUsage::Output => wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        };
        self.if_memory_allows(|device| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })
    }

    fn write_buffer(&self, buffer: &wgpu::Buffer, data: &[u8]) {
        self.queue.write_buffer(buffer, 0, data);
    }

    fn create_texture(
        &self,
        descriptor: &TextureDescriptor<'_>,
    ) -> Result<WgpuTexture, OutOfMemory> {
        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC;
        if descriptor.is_target {
            usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
        }
        let descriptor_of_wgpu = wgpu::TextureDescriptor {
            label: Some(descriptor.label),
            size: wgpu::Extent3d {
                width: descriptor.width,
                height: descriptor.height,
                depth_or_array_layers: descriptor.layers.unwrap_or(1),
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: format(descriptor.format),
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        };
        let texture = self.if_memory_allows(|device| device.create_texture(&descriptor_of_wgpu))?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            // The default for a single layer would not be an array.
            dimension: descriptor
                .layers
                .map(|_| wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        Ok(WgpuTexture { texture, view })
    }

    fn write_texture(
        &self,
        texture: &WgpuTexture,
        place: Place,
        width: u32,
        height: u32,
        data: &[u8],
    ) {
        self.queue.write_texture(
            at(texture, place),
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * texture.format().bytes_per_pixel()),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    fn create_bind_group_layout(&self, label: &str, bindings: &[Binding]) -> WgpuLayout {
        let buffer = |ty, has_dynamic_offset| wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset,
            min_binding_size: None,
        };
        let texture = |view_dimension| wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension,
            multisampled: false,
        };
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let entry = |(index, binding): (u32, &Binding)| {
            let (visibility, ty) = match binding {
                Binding::Uniform => (both, buffer(wgpu::BufferBindingType::Uniform, true)),
                Binding::Storage => {
                    let ty = wgpu::BufferBindingType::Storage { read_only: true };
                    (both | wgpu::ShaderStages::COMPUTE, buffer(ty, false))
                }
                Binding::Output => {
                    let ty = wgpu::BufferBindingType::Storage { read_only: false };
                    (wgpu::ShaderStages::COMPUTE, buffer(ty, false))
                }
                Binding::Texture => (
                    wgpu::ShaderStages::FRAGMENT,
                    texture(wgpu::TextureViewDimension::D2),
                ),
                Binding::TextureArray => (
                    wgpu::ShaderStages::FRAGMENT,
                    texture(wgpu::TextureViewDimension::D2Array),
                ),
            };
            wgpu::BindGroupLayoutEntry {
                binding: index,
                visibility,
                ty,
                count: None,
            }
        };
        let entries: Vec<_> = (0..).zip(bindings).map(entry).collect();
        let descriptor = wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &entries,
        };
        WgpuLayout {
            layout: self.device.create_bind_group_layout(&descriptor),
            has_uniform: bindings.contains(&Binding::Uniform),
        }
    }

    fn create_bind_group(
        &self,
        label: &str,
        layout: &WgpuLayout,
        resources: &[Resource<'_, Self>],
    ) -> WgpuBindGroup {
        let entries: Vec<_> = (0..)
            .zip(resources)
            .map(|(binding, resource)| wgpu::BindGroupEntry {
                binding,
                resource: match resource {
                    Resource::Uniform(buffer, size) => {
                        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer,
                            offset: 0,
                            size: wgpu::BufferSize::new(*size),
                        })
                    }
                    Resource::Storage(buffer) => buffer.as_entire_binding(),
                    Resource::Texture(texture) => wgpu::BindingResource::TextureView(&texture.view),
                },
            })
            .collect();
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &layout.layout,
            entries: &entries,
        });
        WgpuBindGroup {
            group,
            has_uniform: layout.has_uniform,
        }
    }

    fn create_shader(&self, source: &ShaderSource<'_>) -> wgpu::ShaderModule {
        self.device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(source.label),
                source: wgpu::ShaderSource::Wgsl(source.wgsl.into()),
            })
    }

    fn create_pipeline(&self, descriptor: &PipelineDescriptor<'_, Self>) -> wgpu::RenderPipeline {
        let layouts: Vec<_> = descriptor.layouts.iter().map(|l| Some(&l.layout)).collect();
        let layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(descriptor.label),
                bind_group_layouts: &layouts,
                immediate_size: 0,
            });
        let mut stride = 0;
        let attributes: Vec<_> = (0..)
            .zip(descriptor.attributes)
            .map(|(shader_location, attribute)| {
                let offset = stride;
                stride += attribute.size();
                wgpu::VertexAttribute {
                    format: attribute_format(*attribute),
                    offset,
                    shader_location,
                }
            })
            .collect();
        let instances = Some(wgpu::VertexBufferLayout {
            array_stride: stride,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &attributes,
        });
        let buffers = [instances];
        let descriptor = wgpu::RenderPipelineDescriptor {
            label: Some(descriptor.label),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: descriptor.shader,
                entry_point: Some(descriptor.vertex_entry),
                compilation_options: Default::default(),
                buffers: if attributes.is_empty() { &[] } else { &buffers },
            },
            // The default does not cull, so mirrored transforms are fine.
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: descriptor.shader,
                entry_point: Some(descriptor.fragment_entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: format(descriptor.target_format),
                    blend: descriptor.blend.map(blend_state),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        };
        self.device.create_render_pipeline(&descriptor)
    }

    fn create_compute_pipeline(
        &self,
        descriptor: &ComputePipelineDescriptor<'_, Self>,
    ) -> wgpu::ComputePipeline {
        let layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(descriptor.label),
                bind_group_layouts: &[Some(&descriptor.layout.layout)],
                immediate_size: 0,
            });
        self.device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(descriptor.label),
                layout: Some(&layout),
                module: descriptor.shader,
                entry_point: Some(descriptor.entry),
                compilation_options: Default::default(),
                cache: None,
            })
    }

    fn create_encoder(&self) -> WgpuEncoder {
        WgpuEncoder {
            encoder: self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("frame"),
                }),
            queries: self.timer().as_ref().and_then(GpuTimer::queries),
        }
    }

    fn begin_pass<'e>(
        &self,
        encoder: &'e mut WgpuEncoder,
        label: &str,
        target: &WgpuTexture,
        load: Load,
    ) -> WgpuPass<'e> {
        let timestamp_writes = encoder.queries.as_mut().and_then(timer::times_of_pass);
        let pass = encoder
            .encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: match load {
                            Load::Keep => wgpu::LoadOp::Load,
                            Load::Clear([r, g, b, a]) => {
                                wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a })
                            }
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                timestamp_writes,
                ..Default::default()
            });
        WgpuPass(pass)
    }

    fn copy_texture(
        &self,
        encoder: &mut WgpuEncoder,
        from: (&WgpuTexture, Place),
        to: (&WgpuTexture, Place),
        size: Extent,
    ) {
        encoder.encoder.copy_texture_to_texture(
            at(from.0, from.1),
            at(to.0, to.1),
            wgpu::Extent3d {
                width: size.width,
                height: size.height,
                depth_or_array_layers: size.layers,
            },
        );
    }

    fn compute(
        &self,
        encoder: &mut WgpuEncoder,
        label: &str,
        pipeline: &wgpu::ComputePipeline,
        group: &WgpuBindGroup,
        [x, y]: [u32; 2],
    ) {
        let times = encoder.queries.as_mut().and_then(timer::times_of_pass);
        let timestamp_writes = times.map(|t| wgpu::ComputePassTimestampWrites {
            query_set: t.query_set,
            beginning_of_pass_write_index: t.beginning_of_pass_write_index,
            end_of_pass_write_index: t.end_of_pass_write_index,
        });
        let mut pass = encoder
            .encoder
            .begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(label),
                timestamp_writes,
            });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group.group, &[]);
        pass.dispatch_workgroups(x, y, 1);
    }

    fn copy_buffer_to_texture(
        &self,
        encoder: &mut WgpuEncoder,
        (buffer, offset): (&wgpu::Buffer, u64),
        row_bytes: u32,
        (texture, place): (&WgpuTexture, Place),
        width: u32,
        height: u32,
    ) {
        encoder.encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: None,
                },
            },
            at(texture, place),
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    fn submit(&self, mut encoder: WgpuEncoder, ends_frame: bool) {
        let mut timer = self.timer();
        if let (Some(timer), Some((_, used))) = (timer.as_mut(), &encoder.queries) {
            timer.before_submit(&mut encoder.encoder, *used, ends_frame);
        }
        self.queue.submit([encoder.encoder.finish()]);
        if let Some(timer) = timer.as_mut().filter(|_| ends_frame) {
            timer.read_later();
        }
    }

    fn start_timing(&self) {
        *self.timer() = GpuTimer::new(&self.device, &self.queue);
    }

    fn take_gpu_time(&self) -> Option<Duration> {
        self.timer().as_mut()?.take_result()
    }

    fn wait(&self) {
        // Fails when the device is lost, and then there is nothing to wait for.
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }

    fn read_texture(&self, texture: &WgpuTexture) -> Result<Vec<u8>, BackendError> {
        let (width, height) = (texture.width(), texture.height());
        let row_bytes = width * texture.format().bytes_per_pixel();
        // Each row of the copy has to start at a multiple of 256 bytes.
        let padded_row_bytes = row_bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(padded_row_bytes) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("readback"),
            });
        encoder.copy_texture_to_buffer(
            texture.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row_bytes),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);

        // Mapping is asynchronous: the callback only runs while the device is polled.
        let (sender, receiver) = mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = sender.send(result);
        });
        self.wait();
        let failed = |e: &dyn std::fmt::Display| BackendError(e.to_string());
        let result = receiver.recv().map_err(|e| failed(&e))?;
        result.map_err(|e| failed(&e))?;
        let mapped = buffer.get_mapped_range(..).map_err(|e| failed(&e))?;
        let mut data = Vec::with_capacity(row_bytes as usize * height as usize);
        for row in mapped.chunks_exact(padded_row_bytes as usize) {
            data.extend_from_slice(&row[..row_bytes as usize]);
        }
        Ok(data)
    }
}

impl RenderPass<WgpuBackend> for WgpuPass<'_> {
    fn set_pipeline(&mut self, pipeline: &wgpu::RenderPipeline) {
        self.0.set_pipeline(pipeline);
    }

    fn set_bind_group(&mut self, index: u32, group: &WgpuBindGroup, offset: u32) {
        let offsets: &[u32] = if group.has_uniform { &[offset] } else { &[] };
        self.0.set_bind_group(index, &group.group, offsets);
    }

    fn set_instance_buffer(&mut self, buffer: &wgpu::Buffer) {
        self.0.set_vertex_buffer(0, buffer.slice(..));
    }

    fn set_viewport(&mut self, width: u32, height: u32) {
        self.0
            .set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
        self.0.set_scissor_rect(0, 0, width, height);
    }

    fn draw(&mut self, vertices: u32, instances: Range<u32>) {
        self.0.draw(0..vertices, instances);
    }
}

fn at(texture: &WgpuTexture, place: Place) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        origin: wgpu::Origin3d {
            x: place.x,
            y: place.y,
            z: place.layer,
        },
        ..texture.texture.as_image_copy()
    }
}

fn format(format: TextureFormat) -> wgpu::TextureFormat {
    match format {
        TextureFormat::R8Unorm => wgpu::TextureFormat::R8Unorm,
        TextureFormat::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        TextureFormat::Bgra8Unorm => wgpu::TextureFormat::Bgra8Unorm,
        TextureFormat::Rgba16Float => wgpu::TextureFormat::Rgba16Float,
        TextureFormat::Rgba8UnormSrgb => wgpu::TextureFormat::Rgba8UnormSrgb,
        TextureFormat::Bgra8UnormSrgb => wgpu::TextureFormat::Bgra8UnormSrgb,
    }
}

fn attribute_format(attribute: Attribute) -> wgpu::VertexFormat {
    match attribute {
        Attribute::Float32x4 => wgpu::VertexFormat::Float32x4,
        Attribute::Uint32 => wgpu::VertexFormat::Uint32,
        Attribute::Uint32x4 => wgpu::VertexFormat::Uint32x4,
        Attribute::Sint32x2 => wgpu::VertexFormat::Sint32x2,
    }
}

fn blend_state(blend: Blend) -> wgpu::BlendState {
    let factor = |factor| match factor {
        BlendFactor::Zero => wgpu::BlendFactor::Zero,
        BlendFactor::One => wgpu::BlendFactor::One,
        BlendFactor::OneMinusSourceAlpha => wgpu::BlendFactor::OneMinusSrcAlpha,
        BlendFactor::TargetAlpha => wgpu::BlendFactor::DstAlpha,
        BlendFactor::OneMinusTargetAlpha => wgpu::BlendFactor::OneMinusDstAlpha,
    };
    let component = wgpu::BlendComponent {
        src_factor: factor(blend.source),
        dst_factor: factor(blend.target),
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState {
        color: component,
        alpha: component,
    }
}
