//! Where a flat layer goes that was turned in space. Shared by both renderers.

use pwart_core::{Affine, Matrix4, Rect};

use crate::{filter::DeviceFilter, mask::PixelRect};

/// Width and height of a layer. One that comes very close to the viewer would otherwise
/// need any amount of pixels.
const MAX_SIZE: f64 = 4096.0;

/// Whatever is closer to the viewer than this, compared to where z is 0, is cut off. Behind
/// the viewer, it would appear upside down.
const MIN_DEPTH: f64 = 1e-3;

/// 3 x 3, by rows. Maps points of a plane to points of another, seen from somewhere.
type Projection = [[f64; 3]; 3];

/// A layer that is drawn flat, and then placed in space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedLayer {
    /// From local units to pixels of the layer. Everything in the layer is drawn with this.
    pub to_layer: Affine,
    /// Pixels of the layer that have content before any filters. Begins at the origin.
    pub content: PixelRect,
    /// The same with filters.
    pub shown: PixelRect,
    /// Contains every device pixel that it changes.
    pub bounds_device: Rect,
    /// Rows of the projection from device pixels to pixels of `shown`, counted from its
    /// corner. The third coordinate is positive in front of the viewer.
    pub from_device: [[f32; 3]; 3],
}

impl PlacedLayer {
    /// `bounds` is in local units, and `transform` goes from there to device pixels after
    /// `matrix`. `max_size` is that of a texture. `None` if there is nothing to see.
    pub fn new(
        bounds: Rect,
        matrix: &Matrix4,
        transform: Affine,
        filters: impl FnOnce(Affine) -> Vec<DeviceFilter>,
        max_size: u32,
    ) -> Option<(Self, Vec<DeviceFilter>)> {
        if bounds.is_empty() || !bounds.is_finite() {
            return None;
        }
        let to_device = projection(&matrix.then(transform.into()));
        let [scale_x, scale_y] = stretch(&to_device, bounds)?;
        let (width, height) = (f64::from(bounds.width()), f64::from(bounds.height()));
        let max = MAX_SIZE.min(f64::from(max_size));
        // Whole pixels, so that the edges of the layer are edges of pixels.
        let size = |length: f64, scale: f64| (length * scale).ceil().clamp(1.0, max);
        let (columns, rows) = (size(width, scale_x), size(height, scale_y));
        let to_layer = Affine::translate(-bounds.left, -bounds.top).then(Affine::scale(
            (columns / width) as f32,
            (rows / height) as f32,
        ));
        let to_local = to_layer.inverse()?;
        let content = PixelRect::new(0, 0, columns as i32, rows as i32);
        let filters = filters(to_layer);
        let shown = filters
            .iter()
            .fold(content, |area, filter| filter.reaches(area));
        let to_corner = Affine::translate(shown.left as f32, shown.top as f32);
        let from_shown = multiply(&to_device, &affine(to_corner.then(to_local)));
        let inverse = inverse(&from_shown)?;
        let bounds_device = projected_bounds(&from_shown, shown)?;
        // The size of all numbers together does not matter, only their sign does.
        let largest = inverse
            .iter()
            .flatten()
            .fold(0.0, |a: f64, b| a.max(b.abs()));
        let from_device = inverse.map(|row| row.map(|v| (v / largest) as f32));
        let layer = Self {
            to_layer,
            content,
            shown,
            bounds_device,
            from_device,
        };
        Some((layer, filters))
    }
}

/// For points with z = 0, which is where everything in a layer is.
fn projection(m: &Matrix4) -> Projection {
    [0, 1, 3].map(|row| [0, 1, 3].map(|column| f64::from(m.columns[column][row])))
}

fn affine(m: Affine) -> Projection {
    projection(&m.into())
}

/// `b` first, then `a`.
fn multiply(a: &Projection, b: &Projection) -> Projection {
    [0, 1, 2].map(|i| [0, 1, 2].map(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

fn apply(m: &Projection, [x, y]: [f64; 2]) -> [f64; 3] {
    m.map(|row| row[0] * x + row[1] * y + row[2])
}

/// `None` for a layer that is seen exactly from the side, for example.
fn inverse(m: &Projection) -> Option<Projection> {
    let minor = |row: usize, column: usize| {
        let [r0, r1] = [(row + 1) % 3, (row + 2) % 3];
        let [c0, c1] = [(column + 1) % 3, (column + 2) % 3];
        m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0]
    };
    let determinant: f64 = (0..3).map(|column| m[0][column] * minor(0, column)).sum();
    let result = [0, 1, 2].map(|i| [0, 1, 2].map(|j| minor(j, i) / determinant));
    let is_usable = result.iter().flatten().all(|v| v.is_finite());
    is_usable.then_some(result)
}

fn corners(left: f64, top: f64, right: f64, bottom: f64) -> [[f64; 2]; 4] {
    [[left, top], [right, top], [right, bottom], [left, bottom]]
}

/// How many device pixels a local unit covers along x and y, where it is largest.
fn stretch(m: &Projection, bounds: Rect) -> Option<[f64; 2]> {
    let [left, top, right, bottom] =
        [bounds.left, bounds.top, bounds.right, bounds.bottom].map(f64::from);
    let mut largest = [0.0_f64; 2];
    for corner in corners(left, top, right, bottom) {
        let [x, y, w] = apply(m, corner);
        // The part in front of the viewer ends somewhere before this corner.
        let w = w.max(MIN_DEPTH);
        for (axis, largest) in largest.iter_mut().enumerate() {
            let dx = (m[0][axis] - x / w * m[2][axis]) / w;
            let dy = (m[1][axis] - y / w * m[2][axis]) / w;
            *largest = largest.max(dx.hypot(dy));
        }
    }
    let is_usable = largest.iter().all(|v| v.is_finite() && *v > 0.0);
    is_usable.then_some(largest)
}

/// Whole pixels around the projection of a rect. `None` if it is behind the viewer.
fn projected_bounds(m: &Projection, area: PixelRect) -> Option<Rect> {
    let [left, top, right, bottom] = [area.left, area.top, area.right, area.bottom].map(f64::from);
    let points = corners(
        left - f64::from(area.left),
        top - f64::from(area.top),
        right - f64::from(area.left),
        bottom - f64::from(area.top),
    );
    let points = points.map(|p| apply(m, p));
    let mut bounds: Option<Rect> = None;
    let mut include = |[x, y, w]: [f64; 3]| {
        let (x, y) = ((x / w) as f32, (y / w) as f32);
        let point = Rect::from_ltrb(x, y, x, y);
        bounds = Some(bounds.map_or(point, |b| b.union(point)));
    };
    for (i, a) in points.iter().enumerate() {
        let b = &points[(i + 1) % 4];
        if a[2] >= MIN_DEPTH {
            include(*a);
        }
        // Cut off what is too close.
        if (a[2] < MIN_DEPTH) != (b[2] < MIN_DEPTH) {
            let t = (MIN_DEPTH - a[2]) / (b[2] - a[2]);
            include([0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t));
        }
    }
    // Soft edges reach a little farther.
    let bounds = bounds?.outset(1.0, 1.0).round_out();
    let everywhere = Rect::from_ltrb(-1e9, -1e9, 1e9, 1e9);
    let bounds = if bounds.is_finite() {
        bounds.intersection(everywhere)
    } else {
        everywhere
    };
    (!bounds.is_empty()).then_some(bounds)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: Rect = Rect::from_ltrb(-50.0, -30.0, 50.0, 30.0);

    fn place(matrix: Matrix4, transform: Affine) -> Option<PlacedLayer> {
        let placed = PlacedLayer::new(CARD, &matrix, transform, |_| Vec::new(), 8192);
        placed.map(|(layer, _)| layer)
    }

    #[test]
    fn flat_layers_have_the_pixels_of_the_screen() {
        let layer = place(Matrix4::IDENTITY, Affine::translate(80.0, 60.0)).unwrap();
        assert_eq!(layer.content, PixelRect::new(0, 0, 100, 60));
        assert_eq!(
            layer.bounds_device,
            Rect::from_ltrb(29.0, 29.0, 131.0, 91.0)
        );
        let [x, y, w] = layer.from_device.map(|r| r[0] * 30.5 + r[1] * 31.5 + r[2]);
        assert!((x / w - 0.5).abs() < 1e-4 && (y / w - 1.5).abs() < 1e-4);
    }

    #[test]
    fn the_nearest_part_decides_about_the_size() {
        let turned = Matrix4::rotate_y(1.0).then(Matrix4::perspective(100.0));
        let layer = place(turned, Affine::IDENTITY).unwrap();
        // The left edge is closer to the viewer, and therefore higher.
        let nearest = 1.0 / (1.0 - 50.0 * 1.0_f64.sin() / 100.0);
        assert_eq!(layer.content.bottom, (60.0 * nearest).ceil() as i32);
    }

    #[test]
    fn invisible_layers_are_left_out() {
        // From the side, behind the viewer, and with nonsense.
        assert!(place(Matrix4::scale(0.0, 1.0, 1.0), Affine::IDENTITY).is_none());
        let behind = Matrix4::translate(0.0, 0.0, 300.0).then(Matrix4::perspective(100.0));
        assert!(place(behind, Affine::IDENTITY).is_none());
        assert!(place(Matrix4::scale(f32::NAN, 1.0, 1.0), Affine::IDENTITY).is_none());
        assert!(place(Matrix4::IDENTITY, Affine::scale(0.0, 0.0)).is_none());
    }

    #[test]
    fn layers_that_reach_behind_the_viewer_stay_limited() {
        let through = Matrix4::rotate_y(1.4).then(Matrix4::perspective(20.0));
        let layer = place(through, Affine::scale(10.0, 10.0)).unwrap();
        assert!(layer.content.right <= 4096 && layer.content.bottom <= 4096);
        assert!(layer.bounds_device.is_finite());
    }
}
