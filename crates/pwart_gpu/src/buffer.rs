use crate::Error;

/// GPU buffer that grows to fit its contents and is reused between frames.
pub(crate) struct GrowBuffer {
    label: &'static str,
    usage: wgpu::BufferUsages,
    max_size: u64,
    buffer: wgpu::Buffer,
}

impl GrowBuffer {
    const INITIAL_SIZE: u64 = 4096;

    pub fn new(device: &wgpu::Device, label: &'static str, usage: wgpu::BufferUsages) -> Self {
        let limits = device.limits();
        let mut max_size = limits.max_buffer_size;
        if usage.contains(wgpu::BufferUsages::STORAGE) {
            max_size = max_size.min(limits.max_storage_buffer_binding_size);
        }
        let usage = usage | wgpu::BufferUsages::COPY_DST;
        Self {
            label,
            usage,
            max_size,
            buffer: create(device, label, usage, Self::INITIAL_SIZE),
        }
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    /// Makes room for `size` bytes. Returns true when the buffer was replaced,
    /// which invalidates every bind group using it.
    pub fn reserve(&mut self, device: &wgpu::Device, size: usize) -> Result<bool, Error> {
        let size = size as u64;
        if size > self.max_size {
            return Err(Error::PictureTooLarge {
                what: self.label,
                size,
                max: self.max_size,
            });
        }
        if size <= self.buffer.size() {
            return Ok(false);
        }
        let new_size = size.next_power_of_two().min(self.max_size);
        self.buffer = create(device, self.label, self.usage, new_size);
        Ok(true)
    }
}

fn create(
    device: &wgpu::Device,
    label: &str,
    usage: wgpu::BufferUsages,
    size: u64,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}
