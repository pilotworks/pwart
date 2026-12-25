use pwart_core::{Affine, Paint, Pixmap, Rect};

use crate::blend;

/// Fills a transformed rect. Works in `f64` so rounding stays far below what
/// the 8-bit result can show.
pub(crate) fn fill(pixmap: &mut Pixmap, rect: Rect, transform: Affine, paint: &Paint) {
    let det = transform.determinant();
    if !transform.is_finite() || det == 0.0 {
        return;
    }
    let [a, b, c, d, e, f] = [
        transform.a,
        transform.b,
        transform.c,
        transform.d,
        transform.e,
        transform.f,
    ]
    .map(f64::from);
    let [left, top, right, bottom] = [rect.left, rect.top, rect.right, rect.bottom].map(f64::from);

    // Local units per device pixel, perpendicular to each pair of edges.
    let unit_x = c.hypot(d) / det.abs();
    let unit_y = a.hypot(b) / det.abs();

    // Pixels farther than half a pixel from the rect have no coverage.
    let xs = [left - unit_x, right + unit_x];
    let ys = [top - unit_y, bottom + unit_y];
    let corners = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(i, j)| (xs[i], ys[j]));
    let columns = pixel_range(corners.map(|(x, y)| a * x + c * y + e), pixmap.width());
    let rows = pixel_range(corners.map(|(x, y)| b * x + d * y + f), pixmap.height());

    let color = paint.premultiplied_color().map(f64::from);
    let width = pixmap.width() as usize;
    for row in rows {
        for column in columns.clone() {
            // Map the pixel center back to local space.
            let x_device = column as f64 + 0.5 - e;
            let y_device = row as f64 + 0.5 - f;
            let x_local = (d * x_device - c * y_device) / det;
            let y_local = (a * y_device - b * x_device) / det;

            let coverage = overlap((x_local - left) / unit_x, (right - x_local) / unit_x)
                * overlap((y_local - top) / unit_y, (bottom - y_local) / unit_y);
            if coverage > 0.0 {
                let pixel = &mut pixmap.pixels_mut()[row * width + column];
                blend(pixel, color, coverage, paint.blend);
            }
        }
    }
}

/// How much of a one-pixel-wide interval lies between two parallel edges, given
/// the signed distance from its center to each edge (positive means inside).
fn overlap(to_first: f64, to_second: f64) -> f64 {
    (to_first.min(0.5) + to_second.min(0.5)).max(0.0)
}

/// Pixel indices in `0..size` touched by an interval containing all `values`.
fn pixel_range(values: [f64; 4], size: u32) -> std::ops::Range<usize> {
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let clamp = |v: f64| v.clamp(0.0, f64::from(size)) as usize;
    clamp(min.floor())..clamp(max.ceil())
}
