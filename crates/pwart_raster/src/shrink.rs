//! Smaller copies of images. Linear filtering looks at four pixels, so an image that
//! is shrunk to less than half its size would lose most of them, and flicker when it
//! moves. Used by both renderers, because it is part of what drawing images means.

use pwart_core::{Affine, AlphaType, Image, Paint, Rect, Sampling, Shader};

/// How many pixels of an image become one, along each axis. Powers of two.
pub type ShrinkFactors = [u32; 2];

/// Images are never larger than this, so more would be pointless.
const MAX_FACTOR: u32 = 1 << 16;

/// The copy that a paint should use under a transform: one that has to be shrunk to
/// less than its size, but not to less than half of it. `None` if that is the image
/// itself, or if there is no image.
pub fn shrink_factors(paint: &Paint, transform: Affine) -> Option<ShrinkFactors> {
    let Shader::Image {
        transform: to_local,
        sampling: Sampling::Linear,
        source,
        ..
    } = &paint.shader
    else {
        return None;
    };
    let Affine { a, b, c, d, .. } = to_local.then(transform);
    // Device pixels per image pixel along the axes of the image.
    let scales = [a.hypot(b), c.hypot(d)];
    let sizes = [source.width(), source.height()];
    let factors = [0, 1].map(|i| {
        let mut factor = 1;
        // Nothing gets smaller than a single pixel.
        while scales[i] * factor as f32 <= 0.5 && (factor as f32) < sizes[i] && factor < MAX_FACTOR
        {
            factor *= 2;
        }
        factor
    });
    (factors != [1, 1]).then_some(factors)
}

/// The same paint with a smaller image. It only contains the part that the paint uses,
/// so that nothing around it can bleed in, and tiles still fit together.
///
/// `known` is the image from an earlier call with the same image, source and factors.
pub fn shrunk_paint(paint: &Paint, factors: ShrinkFactors, known: Option<Image>) -> Option<Paint> {
    let Shader::Image {
        image,
        source,
        transform,
        tile_x,
        tile_y,
        sampling,
    } = &paint.shader
    else {
        return None;
    };
    let small = known.or_else(|| shrunk_image(image, *source, factors))?;
    let (width, height) = (small.width() as f32, small.height() as f32);
    let to_source = Affine::scale(source.width() / width, source.height() / height)
        .then(Affine::translate(source.left, source.top));
    Some(Paint {
        shader: Shader::Image {
            image: small,
            source: Rect::from_ltrb(0.0, 0.0, width, height),
            transform: to_source.then(*transform),
            tile_x: *tile_x,
            tile_y: *tile_y,
            sampling: *sampling,
        },
        ..paint.clone()
    })
}

/// `source` consists of whole pixels inside of the image.
fn shrunk_image(image: &Image, source: Rect, factors: ShrinkFactors) -> Option<Image> {
    let [left, top, right, bottom] =
        [source.left, source.top, source.right, source.bottom].map(|v| v as usize);
    let columns = shares(right - left, factors[0]);
    let rows = shares(bottom - top, factors[1]);
    let (width, height) = (columns.last()?.index + 1, rows.last()?.index + 1);
    let stride = image.width() as usize;
    let mut pixels = Vec::with_capacity(width * height * 4);
    // Rows are added up first, at full width. Such a loop does the same for all
    // numbers, so the CPU can do many of them at once, and only the few finished rows
    // remain for the harder direction.
    let mut sums = vec![0.0; columns.len() * 4];
    let mut line = vec![[0.0; 4]; width];
    for (y, row) in (top..bottom).zip(&rows) {
        let source = &image.pixels().data()[(y * stride + left) * 4..][..sums.len()];
        for (sum, value) in sums.iter_mut().zip(source) {
            *sum += f32::from(*value) * row.first;
        }
        if !row.completes {
            continue;
        }
        line.fill([0.0; 4]);
        for (color, column) in sums.as_chunks().0.iter().zip(&columns) {
            add(&mut line[column.index], *color, column.first);
            if column.second > 0.0 {
                add(&mut line[column.index + 1], *color, column.second);
            }
        }
        // Weights add up to 1, so these stay valid premultiplied colors.
        pixels.extend(line.iter().flat_map(|c| c.map(|v| (v + 0.5) as u8)));
        for (sum, value) in sums.iter_mut().zip(source) {
            *sum = f32::from(*value) * row.second;
        }
    }
    Image::from_rgba8(
        width as u32,
        height as u32,
        pixels,
        AlphaType::Premultiplied,
    )
    .ok()
}

fn add(sum: &mut [f32; 4], color: [f32; 4], weight: f32) {
    for (sum, value) in sum.iter_mut().zip(color) {
        *sum += value * weight;
    }
}

/// How one pixel is distributed. It never touches more than two of the larger ones.
struct Share {
    index: usize,
    /// Part of the large pixel `index` that this pixel makes up.
    first: f32,
    /// The same for the next one.
    second: f32,
    /// No later pixel contributes to `index`.
    completes: bool,
}

/// Fits `size` pixels into a `factor`-th as many, rounded up. If that is not a whole
/// number, all of them cover a bit less than `factor` pixels each.
fn shares(size: usize, factor: u32) -> Vec<Share> {
    let count = size.div_ceil(factor as usize);
    // In units of which a small pixel has `count` and a large one `size`.
    let share = |i: usize| {
        let (start, end) = (i * count, (i + 1) * count);
        let index = start / size;
        let edge = (index + 1) * size;
        let part = |units: usize| units as f32 / size as f32;
        Share {
            index,
            first: part(end.min(edge) - start),
            second: part(end.saturating_sub(edge)),
            completes: end >= edge,
        }
    };
    (0..size).map(share).collect()
}

#[cfg(test)]
mod tests {
    use pwart_core::Color;

    use super::*;

    fn paint(image: Image, source: Rect, scale: [f32; 2]) -> Paint {
        let mut paint = Paint::new(Shader::image(image));
        if let Shader::Image {
            source: s,
            transform,
            ..
        } = &mut paint.shader
        {
            *s = source;
            *transform = Affine::scale(scale[0], scale[1]);
        }
        paint
    }

    fn gradient(width: u32, height: u32) -> Image {
        let pixel = |i: u32| [(i % width) as u8, (i / width) as u8, 7, 255];
        let pixels = (0..width * height).flat_map(pixel).collect();
        Image::from_rgba8(width, height, pixels, AlphaType::Premultiplied).unwrap()
    }

    fn whole(image: &Image) -> Rect {
        Rect::from_ltrb(0.0, 0.0, image.width() as f32, image.height() as f32)
    }

    #[test]
    fn less_than_a_halving_remains() {
        let image = gradient(64, 64);
        let rect = whole(&image);
        let factors = |x, y| shrink_factors(&paint(image.clone(), rect, [x, y]), Affine::IDENTITY);
        assert_eq!(factors(0.51, 3.0), None);
        assert_eq!(factors(0.5, 1.0), Some([2, 1]));
        assert_eq!(factors(0.3, 0.1), Some([2, 8]));
        // Never less than one pixel.
        assert_eq!(factors(1e-9, 1e-9), Some([64, 64]));
        let rotated = shrink_factors(
            &paint(image.clone(), rect, [0.5, 1.0]),
            Affine::rotate(1.0).then(Affine::scale(0.5, 0.5)),
        );
        assert_eq!(rotated, Some([4, 2]));
        assert_eq!(
            shrink_factors(&Paint::fill(Color::BLACK), Affine::IDENTITY),
            None
        );
    }

    #[test]
    fn pixels_become_the_average_of_their_block() {
        let image = gradient(8, 4);
        let small = shrunk_image(&image, whole(&image), [4, 2]).unwrap();
        assert_eq!((small.width(), small.height()), (2, 2));
        // Averages of 0 to 3 and of 0 to 1, rounded up.
        assert_eq!(small.pixels().pixel(0, 0), [2, 1, 7, 255]);
        assert_eq!(small.pixels().pixel(1, 1), [6, 3, 7, 255]);
    }

    #[test]
    fn odd_sizes_keep_the_average_and_the_place() {
        for size in [1, 3, 5, 7, 100, 101, 255] {
            for factor in [2, 4, 64] {
                let shares = shares(size, factor);
                let count = size.div_ceil(factor as usize);
                let mut sums = vec![0.0; count + 1];
                let mut centers = vec![0.0; count + 1];
                for (i, share) in shares.iter().enumerate() {
                    for (j, weight) in [(0, share.first), (1, share.second)] {
                        sums[share.index + j] += weight;
                        centers[share.index + j] += weight * (i as f32 + 0.5);
                    }
                }
                assert_eq!(shares.iter().filter(|s| s.completes).count(), count);
                assert_eq!(sums.pop(), Some(0.0), "{size} / {factor}");
                let width = size as f32 / count as f32;
                for (i, sum) in sums.iter().enumerate() {
                    assert!((sum - 1.0).abs() < 1e-4, "{size} / {factor}: {sum}");
                    // Coarse, because pixels are split without regard to the inside.
                    let center = (i as f32 + 0.5) * width;
                    assert!((centers[i] - center).abs() < 0.5, "{size} / {factor}");
                }
            }
        }
    }

    #[test]
    fn only_the_source_counts() {
        // White, with a black frame around the source.
        let pixels = (0..100)
            .flat_map(|i| {
                let (x, y) = (i % 10, i / 10);
                let is_inside = (2..7).contains(&x) && (3..8).contains(&y);
                [if is_inside { 255 } else { 0 }; 4]
            })
            .collect();
        let image = Image::from_rgba8(10, 10, pixels, AlphaType::Premultiplied).unwrap();
        let source = Rect::from_ltrb(2.0, 3.0, 7.0, 8.0);
        let small = shrunk_paint(&paint(image, source, [0.4, 0.4]), [2, 2], None).unwrap();
        let Shader::Image {
            image, transform, ..
        } = small.shader
        else {
            panic!("still an image");
        };
        assert!(image.pixels().pixels().iter().all(|p| *p == [255; 4]));
        // Covers the same area as before.
        let area = transform.map_rect_bounds(whole(&image));
        let before = Affine::scale(0.4, 0.4).map_rect_bounds(source);
        for (a, b) in area.corners().iter().zip(before.corners()) {
            assert!((a.x - b.x).abs() < 1e-5 && (a.y - b.y).abs() < 1e-5);
        }
    }
}
