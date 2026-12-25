use std::f64::consts::TAU;

use pwart_core::{Affine, Image, Paint, Rect, Sampling, Shader, Stop, TileMode};

/// Added before choosing the nearest texel. Shrinking by a whole factor puts
/// pixel centers exactly between two texels, where rounding noise would
/// otherwise decide. Must match `shape.wgsl`.
const NEAREST_BIAS: f64 = 1.0 / 1024.0;

const TRANSPARENT: [f64; 4] = [0.0; 4];

/// Premultiplied color of `paint` at a point in local space.
pub(crate) fn color_at(paint: &Paint, [x, y]: [f64; 2]) -> [f64; 4] {
    let from = |center: pwart_core::Point| [x - f64::from(center.x), y - f64::from(center.y)];
    let color = match &paint.shader {
        Shader::Solid(color) => color.premultiplied().map(f64::from),
        Shader::LinearGradient {
            start,
            end,
            stops,
            tile,
        } => {
            let [px, py] = from(*start);
            let dx = f64::from(end.x) - f64::from(start.x);
            let dy = f64::from(end.y) - f64::from(start.y);
            // Projection onto the line from start to end.
            gradient((px * dx + py * dy) / (dx * dx + dy * dy), stops, *tile)
        }
        Shader::RadialGradient {
            center,
            radius,
            stops,
            tile,
        } => {
            let [px, py] = from(*center);
            let t = (px / f64::from(radius.x)).hypot(py / f64::from(radius.y));
            gradient(t, stops, *tile)
        }
        Shader::ConicGradient {
            center,
            start_angle,
            stops,
        } => {
            let [px, py] = from(*center);
            let turns = (py.atan2(px) - f64::from(*start_angle)) / TAU;
            gradient(turns - turns.floor(), stops, TileMode::Clamp)
        }
        Shader::Image {
            image,
            source,
            transform,
            tile_x,
            tile_y,
            sampling,
        } => sample(
            image,
            *source,
            to_image([x, y], *transform),
            [*tile_x, *tile_y],
            *sampling,
        ),
        other => unimplemented!("{other:?}"),
    };
    color.map(|v| v * f64::from(paint.alpha))
}

fn gradient(t: f64, stops: &[Stop], tile: TileMode) -> [f64; 4] {
    let t = match tile {
        TileMode::Clamp => t,
        TileMode::Repeat => t - t.floor(),
        TileMode::Mirror => {
            let t = t.rem_euclid(2.0);
            if t > 1.0 { 2.0 - t } else { t }
        }
        TileMode::Decal if !(0.0..=1.0).contains(&t) => return TRANSPARENT,
        TileMode::Decal => t,
    };
    let color = |stop: &Stop| stop.color.premultiplied().map(f64::from);
    // The first stop after `t`. Stops sharing an offset make a hard edge, and
    // the last of them wins.
    let next = stops.partition_point(|stop| f64::from(stop.offset) <= t);
    if next == 0 {
        return color(&stops[0]);
    }
    if next == stops.len() {
        return color(&stops[next - 1]);
    }
    let (a, b) = (&stops[next - 1], &stops[next]);
    let (start, end) = (f64::from(a.offset), f64::from(b.offset));
    mix(color(a), color(b), (t - start) / (end - start))
}

/// Maps a local point to image pixels.
fn to_image([x, y]: [f64; 2], transform: Affine) -> [f64; 2] {
    let Affine { a, b, c, d, e, f } = transform;
    let [a, b, c, d, e, f] = [a, b, c, d, e, f].map(f64::from);
    let det = a * d - b * c;
    let (x, y) = (x - e, y - f);
    [(d * x - c * y) / det, (a * y - b * x) / det]
}

fn sample(
    image: &Image,
    source: Rect,
    [x, y]: [f64; 2],
    tile: [TileMode; 2],
    sampling: Sampling,
) -> [f64; 4] {
    let texel = |x: f64, y: f64| {
        let column = tile_index(x as i64, source.left as i64, source.right as i64, tile[0]);
        let row = tile_index(y as i64, source.top as i64, source.bottom as i64, tile[1]);
        match (column, row) {
            (Some(x), Some(y)) => image.pixels().pixel(x, y).map(|v| f64::from(v) / 255.0),
            _ => TRANSPARENT,
        }
    };
    match sampling {
        Sampling::Nearest => texel((x + NEAREST_BIAS).floor(), (y + NEAREST_BIAS).floor()),
        Sampling::Linear => {
            // Texel centers are at half coordinates.
            let (x, y) = (x - 0.5, y - 0.5);
            let (left, top) = (x.floor(), y.floor());
            let upper = mix(texel(left, top), texel(left + 1.0, top), x - left);
            let lower = mix(
                texel(left, top + 1.0),
                texel(left + 1.0, top + 1.0),
                x - left,
            );
            mix(upper, lower, y - top)
        }
    }
}

/// Moves a texel index into `start..end`. `None` is transparent.
fn tile_index(index: i64, start: i64, end: i64, tile: TileMode) -> Option<u32> {
    let size = end - start;
    let offset = index.saturating_sub(start);
    let tiled = match tile {
        TileMode::Clamp => offset.clamp(0, size - 1),
        TileMode::Repeat => offset.rem_euclid(size),
        TileMode::Mirror => {
            let offset = offset.rem_euclid(2 * size);
            offset.min(2 * size - 1 - offset)
        }
        TileMode::Decal if (0..size).contains(&offset) => offset,
        TileMode::Decal => return None,
    };
    Some((start + tiled) as u32)
}

pub(crate) fn mix(a: [f64; 4], b: [f64; 4], t: f64) -> [f64; 4] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_modes_continue_the_pattern_in_both_directions() {
        let indices = |tile| -> Vec<_> { (-3..7).map(|i| tile_index(i, 0, 3, tile)).collect() };
        let some = |v: [u32; 10]| v.map(Some).to_vec();
        assert_eq!(
            indices(TileMode::Clamp),
            some([0, 0, 0, 0, 1, 2, 2, 2, 2, 2])
        );
        assert_eq!(
            indices(TileMode::Repeat),
            some([0, 1, 2, 0, 1, 2, 0, 1, 2, 0])
        );
        assert_eq!(
            indices(TileMode::Mirror),
            some([2, 1, 0, 0, 1, 2, 2, 1, 0, 0])
        );
        let mut decal = vec![None; 10];
        decal[3..6].copy_from_slice(&[Some(0), Some(1), Some(2)]);
        assert_eq!(indices(TileMode::Decal), decal);
    }

    #[test]
    fn tiling_stays_inside_the_source() {
        for tile in [TileMode::Clamp, TileMode::Repeat, TileMode::Mirror] {
            for index in -20..20 {
                let i = tile_index(index, 5, 8, tile).unwrap();
                assert!((5..8).contains(&i), "{tile:?} {index} -> {i}");
            }
        }
    }
}
