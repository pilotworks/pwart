use std::{collections::VecDeque, marker::PhantomData, ops::Range, ptr::NonNull, time::Duration};

use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{
    MTLBlitCommandEncoder, MTLBuffer as _, MTLCommandBuffer, MTLCommandBufferStatus,
    MTLCommandEncoder, MTLPrimitiveType, MTLRenderCommandEncoder, MTLScissorRect, MTLViewport,
};
use pwart_hal::RenderPass;

use crate::{
    ARRAY_SIZES_SLOT, INSTANCE_SLOT, MetalBackend, MetalBindGroup, MetalBuffer, MetalPipeline,
    backend::BoundResource, buffer::RawBuffer, slot,
};

pub(crate) type Commands = Retained<ProtocolObject<dyn MTLCommandBuffer>>;

/// Commands that are being recorded.
pub struct MetalEncoder {
    pub(crate) commands: Commands,
}

/// What was handed to the GPU, and how far it got.
#[derive(Default)]
pub(crate) struct Progress {
    /// Oldest first, with their numbers.
    running: VecDeque<(u64, Commands)>,
    submitted: u64,
    done: u64,
    /// The GPU gave up on some commands. What is in the textures is unknown from then on.
    pub has_failed: bool,
    /// In the words of Metal.
    pub failure: Option<String>,
    /// Texture uploads that go before the next submission.
    pub uploads: Option<Uploads>,
    pub timing: Option<Timing>,
}

/// Data on its way into textures.
pub(crate) struct Uploads {
    pub commands: Commands,
    pub blit: Retained<ProtocolObject<dyn MTLBlitCommandEncoder>>,
    /// Where the data waits, and how much of it is used.
    pub staging: Option<(RawBuffer, usize)>,
}

impl Drop for Uploads {
    fn drop(&mut self) {
        // Metal insists on this, even if the commands are never used.
        self.blit.endEncoding();
    }
}

#[derive(Default)]
pub(crate) struct Timing {
    current_frame: Vec<Commands>,
    finished_frame: Vec<Commands>,
}

impl Progress {
    /// Number of the next submission.
    pub fn next(&self) -> u64 {
        self.submitted + 1
    }

    /// Number of the last submission that the GPU has finished, like all before it.
    pub fn done(&mut self) -> u64 {
        while let Some((number, commands)) = self.running.front() {
            match commands.status() {
                MTLCommandBufferStatus::Completed => {}
                MTLCommandBufferStatus::Error => {
                    self.has_failed = true;
                    self.failure = commands
                        .error()
                        .map(|e| e.localizedDescription().to_string());
                }
                _ => break,
            }
            self.done = *number;
            self.running.pop_front();
        }
        self.done
    }

    pub fn submit(&mut self, commands: Commands, ends_frame: bool) {
        // They have to come first.
        if let Some(uploads) = self.uploads.take() {
            let commands = uploads.commands.clone();
            drop(uploads);
            self.commit(commands);
        }
        self.commit(commands);
        if let Some(timing) = self.timing.as_mut().filter(|_| ends_frame) {
            timing.finished_frame = std::mem::take(&mut timing.current_frame);
        }
    }

    fn commit(&mut self, commands: Commands) {
        commands.commit();
        if let Some(timing) = &mut self.timing {
            timing.current_frame.push(commands.clone());
        }
        self.submitted += 1;
        self.running.push_back((self.submitted, commands));
    }

    pub fn wait(&mut self) {
        if let Some((_, last)) = self.running.back() {
            last.waitUntilCompleted();
        }
        self.done();
    }

    pub fn take_gpu_time(&mut self) -> Option<Duration> {
        let frame = &mut self.timing.as_mut()?.finished_frame;
        let is_done = |c: &Commands| c.status() == MTLCommandBufferStatus::Completed;
        if frame.is_empty() || !frame.iter().all(is_done) {
            return None;
        }
        let start = frame.iter().map(|c| c.GPUStartTime());
        let end = frame.iter().map(|c| c.GPUEndTime());
        let seconds = end.fold(0.0, f64::max) - start.fold(f64::INFINITY, f64::min);
        frame.clear();
        Duration::try_from_secs_f64(seconds).ok()
    }
}

/// Enough for the largest shader. The values do not matter: the shaders are translated
/// without any checks that would read them.
pub(crate) static ARRAY_SIZES: [u32; 16] = [0; 16];

/// A render pass that is being recorded.
pub struct MetalPass<'e> {
    encoder: Retained<ProtocolObject<dyn MTLRenderCommandEncoder>>,
    /// Nothing else can be recorded at the same time.
    recording: PhantomData<&'e mut MetalEncoder>,
}

impl MetalPass<'_> {
    pub(crate) fn new(encoder: Retained<ProtocolObject<dyn MTLRenderCommandEncoder>>) -> Self {
        let sizes = NonNull::from(&ARRAY_SIZES).cast();
        let length = size_of_val(&ARRAY_SIZES);
        // SAFETY: `sizes` points to `length` bytes, which Metal copies.
        unsafe {
            encoder.setVertexBytes_length_atIndex(sizes, length, ARRAY_SIZES_SLOT);
            encoder.setFragmentBytes_length_atIndex(sizes, length, ARRAY_SIZES_SLOT);
        }
        Self {
            encoder,
            recording: PhantomData,
        }
    }
}

impl Drop for MetalPass<'_> {
    fn drop(&mut self) {
        self.encoder.endEncoding();
    }
}

impl RenderPass<MetalBackend> for MetalPass<'_> {
    fn set_pipeline(&mut self, pipeline: &MetalPipeline) {
        self.encoder.setRenderPipelineState(&pipeline.0);
    }

    fn set_bind_group(&mut self, index: u32, group: &MetalBindGroup, offset: u32) {
        for (binding, resource) in group.0.iter().enumerate() {
            let slot = slot(index as usize, binding);
            let (buffer, offset) = match resource {
                BoundResource::Texture(texture) => {
                    // SAFETY: The slot is in the range that Metal has, and the encoder
                    // keeps the texture alive.
                    unsafe { self.encoder.setFragmentTexture_atIndex(Some(texture), slot) };
                    continue;
                }
                BoundResource::Uniform(buffer) => (buffer.current(), offset as usize),
                BoundResource::Storage(buffer) => (buffer.current(), 0),
            };
            assert!(offset < buffer.length());
            // SAFETY: As above, and the offset is inside of the buffer.
            unsafe {
                self.encoder
                    .setVertexBuffer_offset_atIndex(Some(&buffer), offset, slot);
                self.encoder
                    .setFragmentBuffer_offset_atIndex(Some(&buffer), offset, slot);
            }
        }
    }

    fn set_instance_buffer(&mut self, buffer: &MetalBuffer) {
        // SAFETY: The slot is in the range that Metal has, and the encoder keeps the
        // buffer alive.
        unsafe {
            self.encoder
                .setVertexBuffer_offset_atIndex(Some(&buffer.current()), 0, INSTANCE_SLOT);
        }
    }

    fn set_viewport(&mut self, width: u32, height: u32) {
        self.encoder.setViewport(MTLViewport {
            originX: 0.0,
            originY: 0.0,
            width: f64::from(width),
            height: f64::from(height),
            znear: 0.0,
            zfar: 1.0,
        });
        self.encoder.setScissorRect(MTLScissorRect {
            x: 0,
            y: 0,
            width: width as usize,
            height: height as usize,
        });
    }

    fn draw(&mut self, vertices: u32, instances: Range<u32>) {
        // Metal does not allow empty draws.
        if vertices == 0 || instances.is_empty() {
            return;
        }
        // SAFETY: The renderer has set a pipeline and everything that it reads, and the
        // instances are in the instance buffer. See `Backend` about mistakes.
        unsafe {
            self.encoder
                .drawPrimitives_vertexStart_vertexCount_instanceCount_baseInstance(
                    MTLPrimitiveType::Triangle,
                    0,
                    vertices as usize,
                    instances.len(),
                    instances.start as usize,
                );
        }
    }
}
