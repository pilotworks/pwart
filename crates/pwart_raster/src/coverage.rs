use pwart_core::{Affine, RRect, Rect};

/// left, top, right, bottom
pub(crate) type Bounds = [f64; 4];

/// A usable transform between local and device space.
#[derive(Clone)]
pub(crate) struct Space {
    /// a, b, c, d, e, f
    forward: [f64; 6],
    /// How local x changes with device x and y. A row of the inverse matrix.
    x_gradient: [f64; 2],
    y_gradient: [f64; 2],
    /// Local units per device pixel, perpendicular to vertical and to horizontal
    /// local edges.
    units: [f64; 2],
}

impl Space {
    pub fn new(transform: Affine) -> Option<Self> {
        transform.inverse()?;
        let Affine { a, b, c, d, e, f } = transform;
        let forward @ [a, b, c, d, ..] = [a, b, c, d, e, f].map(f64::from);
        let det = a * d - b * c;
        Some(Self {
            forward,
            x_gradient: [d / det, -c / det],
            y_gradient: [-b / det, a / det],
            units: [c.hypot(d) / det.abs(), a.hypot(b) / det.abs()],
        })
    }

    pub fn to_local(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let (x, y) = (x - self.forward[4], y - self.forward[5]);
        [self.x_gradient, self.y_gradient].map(|g| g[0] * x + g[1] * y)
    }

    /// Bounding box of a local rect grown by `margin` device pixels.
    pub fn device_bounds(&self, rect: Rect, margin: f64) -> Bounds {
        let [a, b, c, d, e, f] = self.forward;
        let [left, top, right, bottom] = to_f64(rect);
        let [dx, dy] = self.units.map(|u| u * margin);
        let xs = [left - dx, right + dx];
        let ys = [top - dy, bottom + dy];
        let corners = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(i, j)| (xs[i], ys[j]));
        let x = corners.map(|(x, y)| a * x + c * y + e);
        let y = corners.map(|(x, y)| b * x + d * y + f);
        let min = |v: [f64; 4]| v.into_iter().fold(f64::INFINITY, f64::min);
        let max = |v: [f64; 4]| v.into_iter().fold(f64::NEG_INFINITY, f64::max);
        [min(x), min(y), max(x), max(y)]
    }
}

fn to_f64(rect: Rect) -> Bounds {
    [rect.left, rect.top, rect.right, rect.bottom].map(f64::from)
}

/// Coverage of a rect at `p`: along each axis, how much of a one-pixel interval
/// around `p` lies between the two edges. Exact when axis-aligned.
pub(crate) fn box_coverage(bounds: Bounds, p: [f64; 2], units: [f64; 2]) -> f64 {
    let overlap = |axis: usize| {
        let to_first = (p[axis] - bounds[axis]) / units[axis];
        let to_second = (bounds[axis + 2] - p[axis]) / units[axis];
        (to_first.min(0.5) + to_second.min(0.5)).max(0.0)
    };
    overlap(0) * overlap(1)
}

pub(crate) fn rrect_coverage(shape: &RRect, p: [f64; 2], space: &Space) -> f64 {
    let bounds = to_f64(shape.rect);
    let mut coverage = box_coverage(bounds, p, space.units);
    // Top-left, top-right, bottom-right, bottom-left.
    let corners = [(0, 1), (2, 1), (2, 3), (0, 3)];
    for (radius, (x, y)) in shape.radii.iter().zip(corners) {
        if coverage == 0.0 || radius.x <= 0.0 {
            continue;
        }
        let radius = [f64::from(radius.x), f64::from(radius.y)];
        // Points from the rect towards the outside of this corner.
        let outward = [
            if x == 0 { -1.0 } else { 1.0 },
            if y == 1 { -1.0 } else { 1.0 },
        ];
        let corner = [bounds[x], bounds[y]];
        // From the center of the ellipse to `p`.
        let offset = [0, 1].map(|i| p[i] - (corner[i] - outward[i] * radius[i]));
        if offset[0] * outward[0] > 0.0 && offset[1] * outward[1] > 0.0 {
            coverage = coverage.min(ellipse_coverage(offset, radius, space));
        }
    }
    coverage
}

/// Coverage near the edge of an ellipse centered at the origin.
///
/// `|p / radius| - 1` is zero on the edge. Dividing it by the length of its
/// gradient, taken in device space, gives the distance to the edge in pixels:
/// exact for circles, a close estimate near the edge of any other ellipse.
fn ellipse_coverage(p: [f64; 2], radius: [f64; 2], space: &Space) -> f64 {
    let q = [p[0] / radius[0], p[1] / radius[1]];
    let length = q[0].hypot(q[1]);
    let local_gradient = [q[0] / radius[0] / length, q[1] / radius[1] / length];
    let [gx, gy] = [0, 1]
        .map(|i| local_gradient[0] * space.x_gradient[i] + local_gradient[1] * space.y_gradient[i]);
    let distance = (length - 1.0) / gx.hypot(gy);
    (0.5 - distance).clamp(0.0, 1.0)
}
