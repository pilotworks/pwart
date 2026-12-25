use pwart_hal::{Backend, BufferUsage};

use crate::Error;

/// GPU buffer that grows to fit its contents and is reused between frames.
pub(crate) struct GrowBuffer<B: Backend> {
    label: &'static str,
    usage: BufferUsage,
    size: u64,
    max_size: u64,
    buffer: B::Buffer,
}

impl<B: Backend> GrowBuffer<B> {
    const INITIAL_SIZE: u64 = 4096;

    pub fn new(gpu: &B, label: &'static str, usage: BufferUsage) -> Self {
        let limits = gpu.capabilities();
        Self {
            label,
            usage,
            size: Self::INITIAL_SIZE,
            max_size: match usage {
                BufferUsage::Storage | BufferUsage::Output => limits.max_storage_buffer_size,
                BufferUsage::Uniform | BufferUsage::Vertex => limits.max_buffer_size,
            },
            buffer: gpu.create_buffer(label, usage, Self::INITIAL_SIZE),
        }
    }

    pub fn buffer(&self) -> &B::Buffer {
        &self.buffer
    }

    /// Makes room for `size` bytes. Returns true when the buffer was replaced,
    /// which invalidates every bind group using it.
    pub fn reserve(&mut self, gpu: &B, size: usize) -> Result<bool, Error> {
        let size = size as u64;
        if size > self.max_size {
            return Err(Error::PictureTooLarge {
                what: self.label,
                size,
                max: self.max_size,
            });
        }
        if size <= self.size {
            return Ok(false);
        }
        self.size = size.next_power_of_two().min(self.max_size);
        self.buffer = gpu.create_buffer(self.label, self.usage, self.size);
        Ok(true)
    }

    /// Replaces the content. There must be room for it.
    pub fn write(&self, gpu: &B, data: &[u8]) {
        gpu.write_buffer(&self.buffer, data);
    }
}
