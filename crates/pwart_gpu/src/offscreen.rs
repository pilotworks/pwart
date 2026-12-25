use pwart_core::Pixmap;
use pwart_hal::{Backend, Texture, TextureDescriptor, TextureFormat};

use crate::Error;

/// A texture that can be rendered to and read back to the CPU.
pub struct Offscreen<B: Backend> {
    gpu: B,
    texture: B::Texture,
}

/// The format of every [`Offscreen`].
pub const OFFSCREEN_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

impl<B: Backend> Offscreen<B> {
    pub fn new(gpu: &B, width: u32, height: u32) -> Result<Self, Error> {
        let max = gpu.capabilities().max_texture_size;
        if width == 0 || height == 0 || width > max || height > max {
            return Err(Error::InvalidSize { width, height, max });
        }
        let texture = gpu.create_texture(&TextureDescriptor {
            label: "offscreen target",
            width,
            height,
            layers: None,
            format: OFFSCREEN_FORMAT,
            is_target: true,
        });
        Ok(Self {
            gpu: gpu.clone(),
            texture,
        })
    }

    pub fn texture(&self) -> &B::Texture {
        &self.texture
    }

    /// Copies the texture to the CPU. Blocks until the GPU is done.
    pub fn read(&self) -> Result<Pixmap, Error> {
        let data = self.gpu.read_texture(&self.texture)?;
        let (width, height) = (self.texture.width(), self.texture.height());
        Pixmap::from_premultiplied(width, height, data).ok_or(Error::UnexpectedReadback)
    }
}
