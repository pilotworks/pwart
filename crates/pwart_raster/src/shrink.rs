//! Smaller copies of images. Linear filtering looks at four pixels, so an image that
//! is shrunk to less than half its size would lose most of them, and flicker when it
//! moves. Used by both renderers, because it is part of what drawing images means.

use crate::PlacedLayer;
use pwart_core::{Affine, AlphaType, Image, Op, Paint, Picture, Rect, Sampling, Shader};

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
/// Takes a while for a large image, but only the first time.
pub fn shrunk_paint(paint: &Paint, factors: ShrinkFactors) -> Option<Paint> {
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
    let edges = [source.left, source.top, source.right, source.bottom].map(|v| v as u32);
    let key = [
        edges[0], edges[1], edges[2], edges[3], factors[0], factors[1],
    ];
    let small = image.copy(key, || shrunk_image(image, *source, factors))?;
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

/// Makes the smaller copies of all images that a picture needs. Drawing it then does not
/// have to, which could otherwise delay a frame with large photos.
///
/// Call this on another thread, before the picture is drawn for the first time. If
/// drawing begins earlier, it waits for copies that are not finished yet.
pub fn prepare_images(picture: &Picture) {
    let mut transform = Affine::IDENTITY;
    let mut saved = Vec::new();
    for op in picture.ops() {
        let paint = match *op {
            Op::Save | Op::SaveLayer { .. } => {
                saved.push(transform);
                continue;
            }
            Op::SaveLayer3d { bounds, matrix, .. } => {
                saved.push(transform);
                let matrix = &picture.matrices()[matrix.0 as usize];
                let placed = PlacedLayer::new(bounds, matrix, transform, |_| Vec::new(), u32::MAX);
                transform = placed.map_or(transform, |(layer, _)| layer.to_layer);
                continue;
            }
            Op::Restore => {
                transform = saved.pop().unwrap_or(transform);
                continue;
            }
            Op::Concat(inner) => {
                transform = inner.then(transform);
                continue;
            }
            Op::DrawRect { paint, .. }
            | Op::DrawRRect { paint, .. }
            | Op::DrawDRRect { paint, .. }
            | Op::DrawPath { paint, .. }
            | Op::DrawGlyphs { paint, .. } => paint,
            _ => continue,
        };
        let paint = &picture.paints()[paint.0 as usize];
        if let Some(factors) = shrink_factors(paint, transform) {
            shrunk_paint(paint, factors);
        }
    }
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
    // remain for the harder direction. Whole numbers are faster than fractions here, and
    // exact.
    let mut sums = vec![0_u32; columns.len() * 4];
    let mut line = vec![[0_u64; 4]; width];
    let per_whole = 1.0 / (rows.len() as f64 * columns.len() as f64);
    let factor = factors[0] as usize;
    for (y, row) in (top..bottom).zip(&rows) {
        let source = &image.pixels().data()[(y * stride + left) * 4..][..sums.len()];
        for (sum, value) in sums.iter_mut().zip(source) {
            *sum += u32::from(*value) * row.first;
        }
        if !row.completes {
            continue;
        }
        line.fill([0; 4]);
        let colors: &[[u32; 4]] = sums.as_chunks().0;
        if columns.len().is_multiple_of(factor) {
            // The usual case, where every pixel belongs to a single large one.
            for (sum, block) in line.iter_mut().zip(colors.chunks_exact(factor)) {
                block.iter().for_each(|color| add(sum, *color, 1));
                *sum = sum.map(|v| v * width as u64);
            }
        } else {
            for (color, column) in colors.iter().zip(&columns) {
                add(&mut line[column.index], *color, column.first);
                if column.second > 0 {
                    add(&mut line[column.index + 1], *color, column.second);
                }
            }
        }
        // All weights together are `whole`, so these stay valid premultiplied colors.
        // Multiplying is much faster than dividing.
        let rounded = |v: u64| (v as f64 * per_whole + 0.5) as u8;
        pixels.extend(line.iter().flat_map(|c| c.map(rounded)));
        for (sum, value) in sums.iter_mut().zip(source) {
            *sum = u32::from(*value) * row.second;
        }
    }
    Image::from_rgba8(
        width as u32,
        height as u32,
        pixels,
        AlphaType::Premultiplied,
    )
    .ok()
    .map(|copy| copy.with_color_space(image.color_space()))
}

fn add(sum: &mut [u64; 4], color: [u32; 4], weight: u32) {
    for (sum, value) in sum.iter_mut().zip(color) {
        *sum += u64::from(value) * u64::from(weight);
    }
}

/// How one pixel is distributed. It never touches more than two of the larger ones.
struct Share {
    index: usize,
    /// How much this pixel adds to the large pixel `index`. All that is added to one is
    /// as much as there are small pixels.
    first: u32,
    /// The same for the next one.
    second: u32,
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
        Share {
            index,
            first: (end.min(edge) - start) as u32,
            second: end.saturating_sub(edge) as u32,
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
                        let weight = weight as f32 / size as f32;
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
    fn prepared_images_are_not_made_again() {
        use pwart_core::Canvas;

        let image = gradient(64, 64);
        let place = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
        let mut canvas = Canvas::new(place);
        canvas.with_save(|c| {
            c.concat(Affine::scale(0.5, 0.5));
            let paint = Paint::fill(Color::BLACK);
            c.draw_image(&image, whole(&image), place, Sampling::Linear, &paint);
        });
        let picture = canvas.finish();
        prepare_images(&picture);
        // Ten pixels at half the size are a twelfth of the image.
        let key = [0, 0, 64, 64, 8, 8];
        let copy = image.copy(key, || None).expect("was not prepared");
        assert_eq!((copy.width(), copy.height()), (8, 8));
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
        let small = shrunk_paint(&paint(image, source, [0.4, 0.4]), [2, 2]).unwrap();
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
