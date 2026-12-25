//! Color bitmaps inside fonts, as used for emoji.

use std::io::Cursor;

use harfrust::font::glyph::bitmap::{BitmapGlyph, Origin, Pixels};
use pwart_core::{Affine, AlphaType, GlyphImage, Image};

/// Glyph, size of the strike it comes from, number of halvings.
pub(crate) type Key = (u32, u16, u32);

/// Larger bitmaps are ignored. The largest emoji in use have 160 pixels.
const MAX_SIZE: u32 = 1024;

/// How often to halve a strike, so that less than a halving remains to be done
/// while drawing. Bilinear filtering would skip pixels otherwise.
pub(crate) fn halvings(strike: f32, size: f32) -> u32 {
    let mut count = 0;
    let mut strike = strike;
    while strike >= size * 2.0 && strike >= 2.0 {
        strike /= 2.0;
        count += 1;
    }
    count
}

pub(crate) fn read(
    bitmap: &BitmapGlyph<'_>,
    halvings: u32,
    units_per_em: u16,
) -> Option<GlyphImage> {
    if bitmap.width() > MAX_SIZE || bitmap.height() > MAX_SIZE {
        return None;
    }
    let mut pixels = match bitmap.pixels() {
        Pixels::Png(data) => decode_png(data)?,
        Pixels::Bgra(data) => PixelBuffer {
            width: data.width(),
            height: data.height(),
            data: data
                .data()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|[b, g, r, a]| [*r, *g, *b, *a])
                .collect(),
        },
        // Not in color. The outline looks better at any size.
        Pixels::Mask(_) => return None,
    };

    // Offsets in font units, then in pixels of the strike. Both point up.
    let (ppem_x, ppem_y) = (f32::from(bitmap.ppem_x()), f32::from(bitmap.ppem_y()));
    let units = f32::from(units_per_em);
    let left = bitmap.x_bearing() as f32 / units + bitmap.inner_x_bearing() as f32 / ppem_x;
    let mut top = bitmap.y_bearing() as f32 / units + bitmap.inner_y_bearing() as f32 / ppem_y;
    if bitmap.origin() == Origin::BottomLeft {
        top += pixels.height as f32 / ppem_y;
    }

    let mut scale = 1.0;
    for _ in 0..halvings {
        pixels = pixels.halved();
        scale *= 2.0;
    }
    let data = pixels.data.concat();
    let image =
        Image::from_rgba8(pixels.width, pixels.height, data, AlphaType::Premultiplied).ok()?;
    let transform =
        Affine::scale(scale / ppem_x, scale / ppem_y).then(Affine::translate(left, -top));
    transform.inverse()?;
    Some(GlyphImage { image, transform })
}

/// Premultiplied RGBA.
struct PixelBuffer {
    width: u32,
    height: u32,
    data: Vec<[u8; 4]>,
}

impl PixelBuffer {
    /// Averages blocks of 2 x 2 pixels. Odd sizes are padded with transparency,
    /// so a new pixel always stands for exactly two old ones.
    fn halved(&self) -> Self {
        let (width, height) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let pixel = |x: u32, y: u32| {
            let is_inside = x < self.width && y < self.height;
            let index = y as usize * self.width as usize + x as usize;
            if is_inside { self.data[index] } else { [0; 4] }
        };
        let mut data = Vec::with_capacity(width as usize * height as usize);
        for y in 0..height {
            for x in 0..width {
                let block =
                    [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| pixel(2 * x + dx, 2 * y + dy));
                data.push([0, 1, 2, 3].map(|i| {
                    let sum: u32 = block.iter().map(|p| u32::from(p[i])).sum();
                    ((sum + 2) / 4) as u8
                }));
            }
        }
        Self {
            width,
            height,
            data,
        }
    }
}

/// `None` for anything broken or unreasonably large.
fn decode_png(data: &[u8]) -> Option<PixelBuffer> {
    let limits = png::Limits {
        bytes: 16 * MAX_SIZE as usize * MAX_SIZE as usize,
    };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(data), limits);
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = (reader.info().width, reader.info().height);
    if width == 0 || height == 0 || width > MAX_SIZE || height > MAX_SIZE {
        return None;
    }
    let mut buffer = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    let pixels = &buffer[..info.buffer_size()];
    let data: Vec<[u8; 4]> = match info.color_type {
        png::ColorType::Rgba => pixels.as_chunks::<4>().0.to_vec(),
        png::ColorType::Rgb => {
            let opaque = |[r, g, b]: &[u8; 3]| [*r, *g, *b, 255];
            pixels.as_chunks::<3>().0.iter().map(opaque).collect()
        }
        png::ColorType::GrayscaleAlpha => {
            let gray = |[v, a]: &[u8; 2]| [*v, *v, *v, *a];
            pixels.as_chunks::<2>().0.iter().map(gray).collect()
        }
        png::ColorType::Grayscale => pixels.iter().map(|v| [*v, *v, *v, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    if data.len() != width as usize * height as usize {
        return None;
    }
    let premultiply = |[r, g, b, a]: [u8; 4]| {
        let scale = |v: u8| ((u32::from(v) * u32::from(a) + 127) / 255) as u8;
        [scale(r), scale(g), scale(b), a]
    };
    Some(PixelBuffer {
        width,
        height,
        data: data.into_iter().map(premultiply).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halvings_leave_less_than_a_factor_of_two() {
        assert_eq!(halvings(128.0, 128.0), 0);
        assert_eq!(halvings(128.0, 65.0), 0);
        assert_eq!(halvings(128.0, 64.0), 1);
        assert_eq!(halvings(128.0, 10.0), 3);
        assert_eq!(halvings(20.0, 400.0), 0);
        assert!(halvings(128.0, 0.0) < 10);
    }

    #[test]
    fn halving_averages_and_pads_odd_sizes() {
        let buffer = PixelBuffer {
            width: 3,
            height: 1,
            data: vec![[100, 0, 0, 200], [200, 0, 0, 200], [80, 80, 80, 80]],
        };
        let half = buffer.halved();
        assert_eq!((half.width, half.height), (2, 1));
        // The lower half of each block does not exist and counts as empty.
        assert_eq!(half.data, [[75, 0, 0, 100], [20, 20, 20, 20]]);
    }

    #[test]
    fn broken_pngs_are_rejected() {
        assert!(decode_png(b"").is_none());
        assert!(decode_png(b"\x89PNG\r\n\x1a\n and then nonsense").is_none());
    }
}
