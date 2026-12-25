use std::{cell::RefCell, ptr::NonNull, rc::Rc};

use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{MTLBuffer, MTLDevice, MTLResourceOptions};

pub(crate) type RawBuffer = Retained<ProtocolObject<dyn MTLBuffer>>;

/// A buffer that the CPU writes and the GPU reads, in the same memory.
///
/// The GPU may still be reading the last content when the next one is written. So every
/// write goes to memory that nobody uses, and the old one waits until the GPU is done
/// with it. After a few frames, the same two or three pieces take turns.
#[derive(Clone)]
pub struct MetalBuffer(Rc<Inner>);

struct Inner {
    size: usize,
    memory: RefCell<Memory>,
}

struct Memory {
    current: RawBuffer,
    /// Together with the number of the submission that may be the last to use it.
    waiting: Vec<(u64, RawBuffer)>,
}

impl MetalBuffer {
    pub(crate) fn new(device: &ProtocolObject<dyn MTLDevice>, size: usize) -> Self {
        Self(Rc::new(Inner {
            size,
            memory: RefCell::new(Memory {
                current: allocate(device, size),
                waiting: Vec::new(),
            }),
        }))
    }

    /// What the GPU has to read from now on.
    pub(crate) fn current(&self) -> RawBuffer {
        self.0.memory.borrow().current.clone()
    }

    /// `done` is the number of the last submission that the GPU has finished, and `next`
    /// that of the next one.
    pub(crate) fn write(
        &self,
        device: &ProtocolObject<dyn MTLDevice>,
        data: &[u8],
        done: u64,
        next: u64,
    ) {
        assert!(data.len() <= self.0.size, "the data does not fit");
        if data.is_empty() {
            return;
        }
        let mut memory = self.0.memory.borrow_mut();
        let free = memory.waiting.iter().position(|(last, _)| *last <= done);
        let new = match free {
            Some(index) => memory.waiting.swap_remove(index).1,
            None => allocate(device, self.0.size),
        };
        copy_into(&new, 0, data);
        let old = std::mem::replace(&mut memory.current, new);
        memory.waiting.push((next, old));
    }
}

pub(crate) fn allocate(device: &ProtocolObject<dyn MTLDevice>, size: usize) -> RawBuffer {
    device
        .newBufferWithLength_options(size.max(1), MTLResourceOptions::StorageModeShared)
        .expect("Metal has no memory left for a buffer")
}

/// The caller makes sure that the GPU does not use this part.
pub(crate) fn copy_into(buffer: &RawBuffer, offset: usize, data: &[u8]) {
    assert!(offset + data.len() <= buffer.length());
    let contents: NonNull<u8> = buffer.contents().cast();
    // SAFETY: The buffer is in shared memory, so `contents` points to `length` bytes, and
    // the part written to is inside of them. `data` is not part of the buffer.
    unsafe {
        let target = contents.add(offset);
        target.copy_from_nonoverlapping(NonNull::from(data).cast(), data.len());
    }
}

#[cfg(test)]
mod tests {
    use objc2_metal::MTLCreateSystemDefaultDevice;

    use super::*;

    #[test]
    fn memory_takes_turns_once_the_gpu_is_done_with_it() {
        let device = MTLCreateSystemDefaultDevice().expect("no GPU with Metal");
        let buffer = MetalBuffer::new(&device, 64);
        let address = |buffer: &MetalBuffer| buffer.current().contents();
        // The GPU is always two submissions behind.
        let mut last = address(&buffer);
        for next in 1..100_u64 {
            buffer.write(&device, &[next as u8; 64], next.saturating_sub(3), next);
            assert_ne!(address(&buffer), last, "still in use");
            last = address(&buffer);
        }
        assert!(buffer.0.memory.borrow().waiting.len() <= 4);
    }
}
