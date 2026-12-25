//! Copies of textures on their way to the CPU.

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll, Waker},
};

use pwart_hal::{BackendError, Texture};

use crate::WgpuTexture;

/// A copy that the GPU has been told to make. Ready once the CPU can read it.
pub(crate) struct Readback {
    buffer: wgpu::Buffer,
    /// Of the texture, and of the buffer, where rows begin at multiples of 256 bytes.
    row_bytes: u32,
    padded_row_bytes: u32,
    height: u32,
    mapping: Arc<Mutex<Mapping>>,
}

/// The answer of `wgpu`, or who waits for it.
#[derive(Default)]
struct Mapping {
    result: Option<Result<(), wgpu::BufferAsyncError>>,
    waiting: Option<Waker>,
}

impl Readback {
    pub fn start(device: &wgpu::Device, queue: &wgpu::Queue, texture: &WgpuTexture) -> Self {
        let (width, height) = (texture.width(), texture.height());
        let row_bytes = width * texture.format().bytes_per_pixel();
        let padded_row_bytes = row_bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(padded_row_bytes) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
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
        queue.submit([encoder.finish()]);

        let mapping = Arc::new(Mutex::new(Mapping::default()));
        let answer = mapping.clone();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            let mut mapping = answer.lock().unwrap_or_else(PoisonError::into_inner);
            mapping.result = Some(result);
            if let Some(waker) = mapping.waiting.take() {
                waker.wake();
            }
        });
        Self {
            buffer,
            row_bytes,
            padded_row_bytes,
            height,
            mapping,
        }
    }

    /// The pixels without gaps between rows. `None` if the GPU is not done yet.
    pub fn take(&self) -> Option<Result<Vec<u8>, BackendError>> {
        let mut mapping = self.mapping.lock().unwrap_or_else(PoisonError::into_inner);
        Some(
            mapping
                .result
                .take()?
                .map_err(failed)
                .and_then(|()| self.pixels()),
        )
    }

    fn pixels(&self) -> Result<Vec<u8>, BackendError> {
        let mapped = self.buffer.get_mapped_range(..).map_err(failed)?;
        let mut data = Vec::with_capacity(self.row_bytes as usize * self.height as usize);
        for row in mapped.chunks_exact(self.padded_row_bytes as usize) {
            data.extend_from_slice(&row[..self.row_bytes as usize]);
        }
        Ok(data)
    }
}

impl Future for Readback {
    type Output = Result<Vec<u8>, BackendError>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        // Before looking, or an answer in between would wake nobody.
        self.mapping
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .waiting = Some(context.waker().clone());
        self.take().map_or(Poll::Pending, Poll::Ready)
    }
}

fn failed(error: impl std::fmt::Display) -> BackendError {
    BackendError(error.to_string())
}
