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
    /// Has the format [`OFFSCREEN_FORMAT`]. Its content is undefined until something is
    /// drawn.
    pub fn new(gpu: &B, width: u32, height: u32) -> Result<Self, Error> {
        Self::with_format(gpu, width, height, OFFSCREEN_FORMAT)
    }

    /// For colors outside of `0..=1`, with a renderer for `Rgba16Float`.
    pub fn new_wide(gpu: &B, width: u32, height: u32) -> Result<Self, Error> {
        Self::with_format(gpu, width, height, TextureFormat::Rgba16Float)
    }

    fn with_format(gpu: &B, width: u32, height: u32, format: TextureFormat) -> Result<Self, Error> {
        let max = gpu.capabilities().max_texture_size;
        if width == 0 || height == 0 || width > max || height > max {
            return Err(Error::InvalidSize { width, height, max });
        }
        let texture = gpu.create_texture(&TextureDescriptor {
            label: "offscreen target",
            width,
            height,
            layers: None,
            format,
            is_target: true,
        })?;
        Ok(Self {
            gpu: gpu.clone(),
            texture,
        })
    }

    /// What to pass to [`Renderer::render`](crate::Renderer::render).
    pub fn texture(&self) -> &B::Texture {
        &self.texture
    }

    /// Copies the texture to the CPU. Blocks until the GPU is done.
    pub fn read(&self) -> Result<Pixmap, Error> {
        let data = self.gpu.read_texture(&self.texture)?;
        let (width, height) = (self.texture.width(), self.texture.height());
        Pixmap::from_premultiplied(width, height, data).ok_or(Error::UnexpectedReadback)
    }

    /// Like `read`, for a target from `new_wide`. Premultiplied, with the top row first.
    pub fn read_wide(&self) -> Result<Vec<[f32; 4]>, Error> {
        if self.texture.format() != TextureFormat::Rgba16Float {
            return Err(Error::UnexpectedReadback);
        }
        let data = self.gpu.read_texture(&self.texture)?;
        let pixels = data.as_chunks::<8>().0.iter();
        let half = |pixel: &[u8; 8], i: usize| from_half([pixel[2 * i], pixel[2 * i + 1]]);
        Ok(pixels
            .map(|pixel| [0, 1, 2, 3].map(|i| half(pixel, i)))
            .collect())
    }
}

/// A float with 16 bits: one for the sign, five for the exponent, ten for the rest.
fn from_half(bytes: [u8; 2]) -> f32 {
    let bits = u16::from_le_bytes(bytes);
    let sign = if bits >> 15 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from(bits >> 10 & 31);
    let fraction = f32::from(bits & 1023) / 1024.0;
    sign * match exponent {
        0 => fraction * 2.0_f32.powi(-14),
        31 if fraction == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + fraction) * 2.0_f32.powi(exponent - 15),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats_are_decoded() {
        let decode = |bits: u16| from_half(bits.to_le_bytes());
        assert_eq!(decode(0x3c00), 1.0);
        assert_eq!(decode(0xc000), -2.0);
        assert_eq!(decode(0x3555), 0.333_251_95);
        assert_eq!(decode(0x7bff), 65504.0);
        assert_eq!(decode(0x0001), 2.0_f32.powi(-24));
        assert_eq!(decode(0), 0.0);
        assert!(decode(0x7c01).is_nan());
    }
}
