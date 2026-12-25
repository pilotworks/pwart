use std::{cell::RefCell, ptr::NonNull, rc::Rc, time::Duration};

use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBlendFactor, MTLBlitCommandEncoder, MTLBuffer as _, MTLClearColor, MTLCommandBuffer,
    MTLCommandEncoder as _, MTLCommandQueue, MTLComputeCommandEncoder as _,
    MTLComputePipelineState, MTLCreateSystemDefaultDevice, MTLDevice, MTLDrawable, MTLLoadAction,
    MTLOrigin, MTLPixelFormat, MTLRenderPassDescriptor, MTLRenderPipelineDescriptor,
    MTLRenderPipelineState, MTLSize, MTLStorageMode, MTLStoreAction, MTLTexture,
    MTLTextureDescriptor, MTLTextureType, MTLTextureUsage, MTLVertexDescriptor, MTLVertexFormat,
    MTLVertexStepFunction,
};
use pwart_hal::{
    Attribute, Backend, BackendError, Binding, BlendFactor, BufferUsage, Capabilities,
    ComputePipelineDescriptor, Extent, Load, OutOfMemory, PipelineDescriptor, Place, Resource,
    ShaderSource, Texture, TextureDescriptor, TextureFormat,
};

use crate::{
    ARRAY_SIZES_SLOT, INSTANCE_SLOT, MetalBuffer, MetalEncoder, MetalPass, MetalShader,
    buffer::{RawBuffer, allocate, copy_into},
    commands::{ARRAY_SIZES, Commands, Progress, Timing, Uploads},
    slot,
};

type RawTexture = Retained<ProtocolObject<dyn MTLTexture>>;

/// Small uploads share a piece of memory of this size.
const STAGING_SIZE: usize = 256 << 10;

/// Rows of data for textures begin at a multiple of this, for any format.
const STAGING_ALIGNMENT: usize = 16;

/// Draws with Metal. Belongs to the thread that created it.
#[derive(Clone)]
pub struct MetalBackend {
    shared: Rc<Shared>,
}

struct Shared {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    progress: RefCell<Progress>,
}

impl MetalBackend {
    /// Uses a device of the host. `None` if Metal cannot make a queue for it.
    pub fn new(device: Retained<ProtocolObject<dyn MTLDevice>>) -> Option<Self> {
        let queue = device.newCommandQueue()?;
        Some(Self {
            shared: Rc::new(Shared {
                device,
                queue,
                progress: RefCell::default(),
            }),
        })
    }

    /// Uses the main GPU of the machine. `None` if there is none with Metal.
    pub fn system_default() -> Option<Self> {
        Self::new(MTLCreateSystemDefaultDevice()?)
    }

    /// For everything else that the host draws.
    pub fn device(&self) -> &ProtocolObject<dyn MTLDevice> {
        &self.shared.device
    }

    /// Shows a frame of a window once everything submitted so far is drawn.
    pub fn present(&self, drawable: &ProtocolObject<dyn MTLDrawable>) {
        autoreleasepool(|_| {
            let commands = self.commands();
            commands.presentDrawable(drawable);
            commands.commit();
        });
    }

    fn commands(&self) -> Commands {
        self.shared
            .queue
            .commandBuffer()
            .expect("Metal cannot record any more commands")
    }

    /// Copies data to where the GPU can read it before the next submission. Calls
    /// `record` with that place.
    fn upload(
        &self,
        data: &[u8],
        record: impl FnOnce(&ProtocolObject<dyn MTLBlitCommandEncoder>, &RawBuffer, usize),
    ) {
        let mut progress = self.shared.progress.borrow_mut();
        let uploads = progress.uploads.get_or_insert_with(|| {
            let commands = self.commands();
            let blit = commands.blitCommandEncoder();
            Uploads {
                blit: blit.expect("Metal cannot record any more commands"),
                commands,
                staging: None,
            }
        });
        let staging = uploads
            .staging
            .take()
            .filter(|(buffer, used)| used + data.len() <= buffer.length());
        // The commands keep the old one alive for as long as they need it.
        let staging = staging.or_else(|| {
            let size = data.len().max(STAGING_SIZE);
            allocate(&self.shared.device, size).map(|buffer| (buffer, 0))
        });
        let Some((buffer, offset)) = staging else {
            // The texture would lack some of its content for as long as it exists.
            progress.has_failed = true;
            return;
        };
        copy_into(&buffer, offset, data);
        record(&uploads.blit, &buffer, offset);
        let used = (offset + data.len()).next_multiple_of(STAGING_ALIGNMENT);
        uploads.staging = Some((buffer, used));
    }
}

/// A texture of pwart or of the host. Make one with `from`.
#[derive(Clone)]
pub struct MetalTexture(RawTexture);

impl From<RawTexture> for MetalTexture {
    /// For drawing into a texture of the host, such as that of a window.
    fn from(texture: RawTexture) -> Self {
        Self(texture)
    }
}

impl MetalTexture {
    pub fn texture(&self) -> &ProtocolObject<dyn MTLTexture> {
        &self.0
    }
}

impl Texture for MetalTexture {
    fn width(&self) -> u32 {
        self.0.width() as u32
    }

    fn height(&self) -> u32 {
        self.0.height() as u32
    }

    fn layers(&self) -> u32 {
        self.0.arrayLength() as u32
    }

    fn format(&self) -> TextureFormat {
        match self.0.pixelFormat() {
            MTLPixelFormat::R8Unorm => TextureFormat::R8Unorm,
            MTLPixelFormat::RGBA8Unorm => TextureFormat::Rgba8Unorm,
            MTLPixelFormat::BGRA8Unorm => TextureFormat::Bgra8Unorm,
            MTLPixelFormat::RGBA16Float => TextureFormat::Rgba16Float,
            MTLPixelFormat::RGBA8Unorm_sRGB => TextureFormat::Rgba8UnormSrgb,
            MTLPixelFormat::BGRA8Unorm_sRGB => TextureFormat::Bgra8UnormSrgb,
            other => panic!("pwart cannot draw into textures with the format {other:?}"),
        }
    }

    fn is_copyable(&self) -> bool {
        // Set for windows, unless the host asks for more.
        !self.0.isFramebufferOnly()
    }
}

/// Metal needs no layouts. The slots follow from the numbers of group and binding.
#[derive(Clone)]
pub struct MetalLayout {
    bindings: usize,
}

/// In the order of the binding numbers.
pub struct MetalBindGroup(pub(crate) Vec<BoundResource>);

pub(crate) enum BoundResource {
    Uniform(MetalBuffer),
    Storage(MetalBuffer),
    Texture(RawTexture),
}

pub struct MetalPipeline(pub(crate) Retained<ProtocolObject<dyn MTLRenderPipelineState>>);

pub struct MetalComputePipeline {
    state: Retained<ProtocolObject<dyn MTLComputePipelineState>>,
    workgroup_size: MTLSize,
}

impl Backend for MetalBackend {
    type Buffer = MetalBuffer;
    type Texture = MetalTexture;
    type BindGroupLayout = MetalLayout;
    type BindGroup = MetalBindGroup;
    type Shader = MetalShader;
    type Pipeline = MetalPipeline;
    type ComputePipeline = MetalComputePipeline;
    type Encoder = MetalEncoder;
    type Pass<'e> = MetalPass<'e>;

    fn capabilities(&self) -> Capabilities {
        // Every device since 2014 can do more. But a picture that is too large for one
        // platform should not work on another by accident.
        Capabilities::PORTABLE
    }

    fn is_same_device(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.shared, &other.shared)
    }

    fn is_lost(&self) -> bool {
        let mut progress = self.shared.progress.borrow_mut();
        progress.done();
        progress.has_failed
    }

    fn create_buffer(
        &self,
        _label: &str,
        _usage: BufferUsage,
        size: u64,
    ) -> Result<MetalBuffer, OutOfMemory> {
        MetalBuffer::new(&self.shared.device, size as usize).ok_or(OutOfMemory)
    }

    fn write_buffer(&self, buffer: &MetalBuffer, data: &[u8]) {
        let mut progress = self.shared.progress.borrow_mut();
        let (done, next) = (progress.done(), progress.next());
        if !buffer.write(&self.shared.device, data, done, next) {
            progress.wait();
            let done = progress.done();
            let is_written = buffer.write(&self.shared.device, data, done, next);
            debug_assert!(is_written, "nothing uses the buffer anymore");
        }
    }

    fn create_texture(
        &self,
        descriptor: &TextureDescriptor<'_>,
    ) -> Result<MetalTexture, OutOfMemory> {
        let raw = MTLTextureDescriptor::new();
        // SAFETY: Sizes are checked by the renderer, and Metal reports those that it
        // cannot do.
        unsafe {
            raw.setWidth(descriptor.width as usize);
            raw.setHeight(descriptor.height as usize);
            if let Some(layers) = descriptor.layers {
                raw.setTextureType(MTLTextureType::Type2DArray);
                raw.setArrayLength(layers as usize);
            }
        }
        raw.setPixelFormat(pixel_format(descriptor.format));
        raw.setStorageMode(MTLStorageMode::Private);
        let target = if descriptor.is_target {
            MTLTextureUsage::RenderTarget
        } else {
            MTLTextureUsage::empty()
        };
        raw.setUsage(MTLTextureUsage::ShaderRead | target);
        let texture = self.shared.device.newTextureWithDescriptor(&raw);
        texture.map(MetalTexture).ok_or(OutOfMemory)
    }

    fn write_texture(
        &self,
        texture: &MetalTexture,
        place: Place,
        width: u32,
        height: u32,
        data: &[u8],
    ) {
        let row_bytes = width as usize * texture.format().bytes_per_pixel() as usize;
        assert_eq!(data.len(), row_bytes * height as usize);
        if data.is_empty() {
            return;
        }
        assert!(place.x + width <= texture.width() && place.y + height <= texture.height());
        assert!(place.layer < texture.layers());
        autoreleasepool(|_| {
            self.upload(data, |blit, buffer, offset| {
                // SAFETY: The data is in the buffer at the offset, and the place is inside
                // of the texture.
                unsafe {
                    blit.copyFromBuffer_sourceOffset_sourceBytesPerRow_sourceBytesPerImage_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                        buffer,
                        offset,
                        row_bytes,
                        data.len(),
                        size(width, height),
                        &texture.0,
                        place.layer as usize,
                        0,
                        origin(place),
                    );
                }
            });
        });
    }

    fn create_bind_group_layout(&self, _label: &str, bindings: &[Binding]) -> MetalLayout {
        MetalLayout {
            bindings: bindings.len(),
        }
    }

    fn create_bind_group(
        &self,
        _label: &str,
        layout: &MetalLayout,
        resources: &[Resource<'_, Self>],
    ) -> MetalBindGroup {
        assert_eq!(layout.bindings, resources.len());
        let bound = resources.iter().map(|resource| match resource {
            Resource::Uniform(buffer, _) => BoundResource::Uniform((*buffer).clone()),
            Resource::Storage(buffer) => BoundResource::Storage((*buffer).clone()),
            Resource::Texture(texture) => BoundResource::Texture(texture.0.clone()),
        });
        MetalBindGroup(bound.collect())
    }

    fn create_shader(&self, source: &ShaderSource<'_>) -> MetalShader {
        MetalShader::new(&self.shared.device, source)
    }

    fn create_pipeline(&self, descriptor: &PipelineDescriptor<'_, Self>) -> MetalPipeline {
        let raw = MTLRenderPipelineDescriptor::new();
        raw.setLabel(Some(&NSString::from_str(descriptor.label)));
        let shader = descriptor.shader;
        raw.setVertexFunction(Some(&shader.function(descriptor.vertex_entry)));
        raw.setFragmentFunction(Some(&shader.function(descriptor.fragment_entry)));
        if !descriptor.attributes.is_empty() {
            raw.setVertexDescriptor(Some(&instance_layout(descriptor.attributes)));
        }
        // SAFETY: There are eight attachments.
        let color = unsafe { raw.colorAttachments().objectAtIndexedSubscript(0) };
        color.setPixelFormat(pixel_format(descriptor.target_format));
        if let Some(blend) = descriptor.blend {
            color.setBlendingEnabled(true);
            let (source, target) = (blend_factor(blend.source), blend_factor(blend.target));
            color.setSourceRGBBlendFactor(source);
            color.setSourceAlphaBlendFactor(source);
            color.setDestinationRGBBlendFactor(target);
            color.setDestinationAlphaBlendFactor(target);
        }
        let device = &self.shared.device;
        let pipeline = device.newRenderPipelineStateWithDescriptor_error(&raw);
        MetalPipeline(pipeline.unwrap_or_else(|e| {
            panic!("Metal rejects the pipeline {}: {e}", descriptor.label);
        }))
    }

    fn create_compute_pipeline(
        &self,
        descriptor: &ComputePipelineDescriptor<'_, Self>,
    ) -> MetalComputePipeline {
        let function = descriptor.shader.function(descriptor.entry);
        let device = &self.shared.device;
        let state = device.newComputePipelineStateWithFunction_error(&function);
        let [width, height, depth] = descriptor.shader.workgroup_size(descriptor.entry);
        MetalComputePipeline {
            state: state.unwrap_or_else(|e| {
                panic!("Metal rejects the pipeline {}: {e}", descriptor.label);
            }),
            workgroup_size: MTLSize {
                depth: depth as usize,
                ..size(width, height)
            },
        }
    }

    fn create_encoder(&self) -> MetalEncoder {
        MetalEncoder {
            commands: autoreleasepool(|_| self.commands()),
        }
    }

    fn begin_pass<'e>(
        &self,
        encoder: &'e mut MetalEncoder,
        label: &str,
        target: &MetalTexture,
        load: Load,
    ) -> MetalPass<'e> {
        autoreleasepool(|_| {
            let descriptor = MTLRenderPassDescriptor::new();
            // SAFETY: There are eight attachments.
            let color = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
            color.setTexture(Some(&target.0));
            color.setStoreAction(MTLStoreAction::Store);
            match load {
                Load::Keep => color.setLoadAction(MTLLoadAction::Load),
                Load::Clear([red, green, blue, alpha]) => {
                    color.setLoadAction(MTLLoadAction::Clear);
                    color.setClearColor(MTLClearColor {
                        red,
                        green,
                        blue,
                        alpha,
                    });
                }
            }
            let pass = encoder
                .commands
                .renderCommandEncoderWithDescriptor(&descriptor)
                .expect("Metal cannot record any more commands");
            pass.setLabel(Some(&NSString::from_str(label)));
            MetalPass::new(pass)
        })
    }

    fn copy_texture(
        &self,
        encoder: &mut MetalEncoder,
        from: (&MetalTexture, Place),
        to: (&MetalTexture, Place),
        extent: Extent,
    ) {
        for (texture, place) in [from, to] {
            assert!(place.x + extent.width <= texture.width());
            assert!(place.y + extent.height <= texture.height());
            assert!(place.layer + extent.layers <= texture.layers());
        }
        autoreleasepool(|_| {
            let blit = encoder.commands.blitCommandEncoder();
            let blit = blit.expect("Metal cannot record any more commands");
            for layer in 0..extent.layers {
                // SAFETY: Both areas are inside of their textures.
                unsafe {
                    blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                        &from.0.0,
                        (from.1.layer + layer) as usize,
                        0,
                        origin(from.1),
                        size(extent.width, extent.height),
                        &to.0.0,
                        (to.1.layer + layer) as usize,
                        0,
                        origin(to.1),
                    );
                }
            }
            blit.endEncoding();
        });
    }

    fn compute(
        &self,
        encoder: &mut MetalEncoder,
        label: &str,
        pipeline: &MetalComputePipeline,
        group: &MetalBindGroup,
        [x, y]: [u32; 2],
    ) {
        if x == 0 || y == 0 {
            return;
        }
        autoreleasepool(|_| {
            let pass = encoder.commands.computeCommandEncoder();
            let pass = pass.expect("Metal cannot record any more commands");
            pass.setLabel(Some(&NSString::from_str(label)));
            pass.setComputePipelineState(&pipeline.state);
            for (binding, resource) in group.0.iter().enumerate() {
                let slot = slot(0, binding);
                // SAFETY: The slot is in the range that Metal has, and the encoder keeps
                // everything alive.
                unsafe {
                    match resource {
                        BoundResource::Uniform(buffer) | BoundResource::Storage(buffer) => {
                            pass.setBuffer_offset_atIndex(Some(&buffer.current()), 0, slot);
                        }
                        BoundResource::Texture(texture) => {
                            pass.setTexture_atIndex(Some(texture), slot);
                        }
                    }
                }
            }
            let sizes = NonNull::from(&ARRAY_SIZES).cast();
            // SAFETY: Metal copies the numbers, and all of them are there.
            unsafe {
                pass.setBytes_length_atIndex(sizes, size_of_val(&ARRAY_SIZES), ARRAY_SIZES_SLOT);
            }
            pass.dispatchThreadgroups_threadsPerThreadgroup(size(x, y), pipeline.workgroup_size);
            pass.endEncoding();
        });
    }

    fn copy_buffer_to_texture(
        &self,
        encoder: &mut MetalEncoder,
        (buffer, offset): (&MetalBuffer, u64),
        row_bytes: u32,
        (texture, place): (&MetalTexture, Place),
        width: u32,
        height: u32,
    ) {
        assert!(place.x + width <= texture.width() && place.y + height <= texture.height());
        assert!(place.layer < texture.layers());
        assert!(width * texture.format().bytes_per_pixel() <= row_bytes);
        let buffer = buffer.current();
        let length = row_bytes as usize * height as usize;
        assert!(offset as usize + length <= buffer.length());
        autoreleasepool(|_| {
            let blit = encoder.commands.blitCommandEncoder();
            let blit = blit.expect("Metal cannot record any more commands");
            // SAFETY: Everything that is read and written was checked above.
            unsafe {
                blit.copyFromBuffer_sourceOffset_sourceBytesPerRow_sourceBytesPerImage_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                    &buffer,
                    offset as usize,
                    row_bytes as usize,
                    length,
                    size(width, height),
                    &texture.0,
                    place.layer as usize,
                    0,
                    origin(place),
                );
            }
            blit.endEncoding();
        });
    }

    fn submit(&self, encoder: MetalEncoder, ends_frame: bool) {
        let mut progress = self.shared.progress.borrow_mut();
        progress.submit(encoder.commands, ends_frame);
        // Lets go of commands that are done, even if no buffer is written.
        progress.done();
    }

    fn start_timing(&self) {
        self.shared.progress.borrow_mut().timing = Some(Timing::default());
    }

    fn take_gpu_time(&self) -> Option<Duration> {
        self.shared.progress.borrow_mut().take_gpu_time()
    }

    fn wait(&self) {
        self.shared.progress.borrow_mut().wait();
    }

    fn read_texture(&self, texture: &MetalTexture) -> Result<Vec<u8>, BackendError> {
        let row_bytes = texture.width() as usize * texture.format().bytes_per_pixel() as usize;
        let length = row_bytes * texture.height() as usize;
        let buffer = allocate(&self.shared.device, length)
            .ok_or_else(|| BackendError(OutOfMemory.to_string()))?;
        autoreleasepool(|_| {
            let encoder = self.create_encoder();
            let blit = encoder.commands.blitCommandEncoder();
            let blit = blit.expect("Metal cannot record any more commands");
            // SAFETY: The buffer has room for the whole texture.
            unsafe {
                blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                    &texture.0,
                    0,
                    0,
                    origin(Place::default()),
                    size(texture.width(), texture.height()),
                    &buffer,
                    0,
                    row_bytes,
                    length,
                );
            }
            blit.endEncoding();
            self.submit(encoder, false);
        });
        self.wait();
        if self.is_lost() {
            let failure = self.shared.progress.borrow().failure.clone();
            let reason = failure.unwrap_or_else(|| "for an unknown reason".into());
            return Err(BackendError(format!(
                "the GPU could not finish its work: {reason}"
            )));
        }
        let mut data = vec![0; length];
        // SAFETY: The buffer is in shared memory, has `length` bytes, and the GPU is done
        // with it.
        unsafe {
            buffer
                .contents()
                .cast::<u8>()
                .copy_to_nonoverlapping(NonNull::from(&mut data[..]).cast(), length);
        }
        Ok(data)
    }
}

/// One element per instance, with the attributes in a row.
fn instance_layout(attributes: &[Attribute]) -> Retained<MTLVertexDescriptor> {
    let descriptor = MTLVertexDescriptor::new();
    let mut stride = 0;
    for (index, attribute) in attributes.iter().enumerate() {
        // SAFETY: There are 31 of them, and no pipeline of pwart has that many.
        let raw = unsafe { descriptor.attributes().objectAtIndexedSubscript(index) };
        raw.setFormat(match attribute {
            Attribute::Float32x4 => MTLVertexFormat::Float4,
            Attribute::Uint32 => MTLVertexFormat::UInt,
            Attribute::Uint32x4 => MTLVertexFormat::UInt4,
            Attribute::Sint32x2 => MTLVertexFormat::Int2,
        });
        // SAFETY: The buffer has complete instances, which contain this offset.
        unsafe {
            raw.setOffset(stride);
            raw.setBufferIndex(INSTANCE_SLOT);
        }
        stride += attribute.size() as usize;
    }
    // SAFETY: There are 31 slots, and this is the last one.
    let layout = unsafe { descriptor.layouts().objectAtIndexedSubscript(INSTANCE_SLOT) };
    // SAFETY: Not zero, because there are attributes.
    unsafe { layout.setStride(stride) };
    layout.setStepFunction(MTLVertexStepFunction::PerInstance);
    descriptor
}

fn origin(place: Place) -> MTLOrigin {
    MTLOrigin {
        x: place.x as usize,
        y: place.y as usize,
        z: 0,
    }
}

fn size(width: u32, height: u32) -> MTLSize {
    MTLSize {
        width: width as usize,
        height: height as usize,
        depth: 1,
    }
}

fn pixel_format(format: TextureFormat) -> MTLPixelFormat {
    match format {
        TextureFormat::R8Unorm => MTLPixelFormat::R8Unorm,
        TextureFormat::Rgba8Unorm => MTLPixelFormat::RGBA8Unorm,
        TextureFormat::Bgra8Unorm => MTLPixelFormat::BGRA8Unorm,
        TextureFormat::Rgba16Float => MTLPixelFormat::RGBA16Float,
        TextureFormat::Rgba8UnormSrgb => MTLPixelFormat::RGBA8Unorm_sRGB,
        TextureFormat::Bgra8UnormSrgb => MTLPixelFormat::BGRA8Unorm_sRGB,
    }
}

fn blend_factor(factor: BlendFactor) -> MTLBlendFactor {
    match factor {
        BlendFactor::Zero => MTLBlendFactor::Zero,
        BlendFactor::One => MTLBlendFactor::One,
        BlendFactor::OneMinusSourceAlpha => MTLBlendFactor::OneMinusSourceAlpha,
        BlendFactor::TargetAlpha => MTLBlendFactor::DestinationAlpha,
        BlendFactor::OneMinusTargetAlpha => MTLBlendFactor::OneMinusDestinationAlpha,
    }
}
