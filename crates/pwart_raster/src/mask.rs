//! Turns paths into coverage masks, with exact areas for any path.
//!
//! Summing up signed areas, as many font rasterizers do, is only right when no
//! contours overlap. Here, every row of pixels is cut into bands in which no two
//! edges cross. Inside a band the edges have a fixed order from left to right, so
//! counting windings along it tells which edges really separate inside from
//! outside. Only those contribute area.

use pwart_core::{Affine, Cap, FillRule, Join, Path, Stroke};

use crate::{flatten::flatten, stroke::stroke_lines};

/// Bands are at least this high, in pixels. Edges that cross inside a thinner
/// band are so close together that their order there makes no visible difference.
const MIN_BAND: f64 = 1.0 / 1024.0;

/// Bands times edges in a row of pixels. With more than about a thousand edges
/// across a single row, bands become higher, so that hostile paths do not take
/// forever. Whatever that many edges look like, it is not a clean shape.
const MAX_ROW_WORK: f64 = 1e6;

/// Edges begin and end at multiples of this. That limits how many bands a row can
/// have, however many edges end in it. Corners move by at most half as much, which
/// is an eighth of a step of an 8-bit mask.
const Y_STEP: f64 = MIN_BAND;

/// Block of whole device pixels. `right` and `bottom` are exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PixelRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PixelRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// The smallest block containing the given edges. Saturates at the limits of
    /// `i32`.
    pub fn round_out(left: f64, top: f64, right: f64, bottom: f64) -> Self {
        // Float to int casts saturate.
        Self::new(
            left.floor() as i32,
            top.floor() as i32,
            right.ceil() as i32,
            bottom.ceil() as i32,
        )
    }

    pub fn is_empty(self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    pub fn intersection(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    /// Zero when empty.
    pub fn width(self) -> u32 {
        (i64::from(self.right) - i64::from(self.left)).max(0) as u32
    }

    /// Zero when empty.
    pub fn height(self) -> u32 {
        (i64::from(self.bottom) - i64::from(self.top)).max(0) as u32
    }
}

/// Rounds the translation to steps of 1/1024 of a pixel. Applied to every path
/// before it is rasterized.
///
/// Without it, rounding errors would change the position slightly while
/// scrolling, and cached masks would needlessly be made again. Paths move by at
/// most 1/2048 of a pixel, an eighth of a step of an 8-bit mask.
pub fn snap_position(transform: Affine) -> Affine {
    // Large values are multiples of the step already, so `f32` is enough.
    let snap = |v: f32| ((f64::from(v) * 1024.0).round() / 1024.0) as f32;
    Affine {
        e: snap(transform.e),
        f: snap(transform.f),
        ..transform
    }
}

/// Pixels a transformed path may touch, filled or with a stroke. Based on control
/// points, so it can be larger than needed.
pub fn path_bounds(path: &Path, stroke: Option<&Stroke>, transform: Affine) -> PixelRect {
    use pwart_core::PathElement::*;

    let Affine { a, b, c, d, e, f } = transform;
    let [a, b, c, d, e, f] = [a, b, c, d, e, f].map(f64::from);
    let mut min = [f64::INFINITY; 2];
    let mut max = [f64::NEG_INFINITY; 2];
    let mut add = |p: pwart_core::Point| {
        let (x, y) = (f64::from(p.x), f64::from(p.y));
        for (i, v) in [a * x + c * y + e, b * x + d * y + f]
            .into_iter()
            .enumerate()
        {
            min[i] = min[i].min(v);
            max[i] = max[i].max(v);
        }
    };
    for element in path.elements() {
        match *element {
            MoveTo(p) | LineTo(p) => add(p),
            QuadTo(p, q) => [p, q].into_iter().for_each(&mut add),
            CubicTo(p, q, r) => [p, q, r].into_iter().for_each(&mut add),
            Close => {}
        }
    }
    // How far the pen reaches from the line, in local units.
    let reach = stroke.map_or(0.0, |stroke| {
        let miter = match stroke.join {
            Join::Miter => f64::from(stroke.miter_limit),
            _ => 1.0,
        };
        let cap: f64 = if stroke.cap == Cap::Square { 2.0 } else { 1.0 };
        f64::from(stroke.width) / 2.0 * miter.max(cap.sqrt())
    });
    // A circle of that size becomes an ellipse with this extent.
    let (dx, dy) = (reach * a.hypot(c), reach * b.hypot(d));
    PixelRect::round_out(min[0] - dx, min[1] - dy, max[0] + dx, max[1] + dy)
}

/// Coverage of every pixel in `region`, 0 to 255, row by row. Fills the path, or
/// draws a stroke along it.
pub fn path_mask(
    path: &Path,
    stroke: Option<&Stroke>,
    transform: Affine,
    region: PixelRect,
) -> Vec<u8> {
    match stroke {
        None => fill_lines(region, path.fill_rule(), |line| {
            flatten(path, transform, line);
        }),
        Some(stroke) => fill_lines(region, FillRule::NonZero, |line| {
            stroke_lines(path, stroke, transform, region, line);
        }),
    }
}

/// `lines` passes every edge of the area to the function it is given.
fn fill_lines(
    region: PixelRect,
    rule: FillRule,
    lines: impl FnOnce(&mut dyn FnMut([f64; 2], [f64; 2])),
) -> Vec<u8> {
    let (width, height) = (region.width() as usize, region.height() as usize);
    let mut mask = vec![0; width * height];
    if mask.is_empty() {
        return mask;
    }
    let edges = collect_edges(region, lines);

    let mut next = 0;
    let mut active: Vec<Edge> = Vec::new();
    let mut breaks: Vec<f64> = Vec::new();
    let mut band: Vec<BandEdge> = Vec::new();
    let mut areas = vec![0.0; width + 1];
    for (row, pixels) in mask.chunks_exact_mut(width).enumerate() {
        let (top, bottom) = (row as f64, row as f64 + 1.0);
        active.retain(|edge| edge.y1 > top);
        while next < edges.len() && edges[next].y0 < bottom {
            if edges[next].y1 > top {
                active.push(edges[next]);
            }
            next += 1;
        }
        if active.is_empty() {
            continue;
        }

        // Between two breaks no edge begins or ends.
        breaks.clear();
        breaks.extend([top, bottom]);
        let ends = active.iter().flat_map(|edge| [edge.y0, edge.y1]);
        breaks.extend(ends.filter(|y| *y > top && *y < bottom));
        breaks.sort_unstable_by(f64::total_cmp);
        breaks.dedup();
        areas.fill(0.0);
        for pair in breaks.windows(2) {
            band.clear();
            let spanning = active
                .iter()
                .filter(|edge| edge.y0 <= pair[0] && edge.y1 >= pair[1]);
            band.extend(spanning.map(|edge| BandEdge {
                edge: *edge,
                x_top: edge.x_at(pair[0]),
                x_bottom: edge.x_at(pair[1]),
            }));
            fill_band(&mut band, pair[0], pair[1], rule, &mut areas);
        }

        let mut coverage = 0.0;
        for (pixel, area) in pixels.iter_mut().zip(&areas) {
            coverage += area;
            // Float to int casts saturate.
            *pixel = (coverage * 255.0).round() as u8;
        }
    }
    mask
}

/// Never horizontal. Goes down from `y0` to `y1`.
#[derive(Clone, Copy)]
struct Edge {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    /// 1 when the path goes down here, -1 when it goes up.
    winding: i32,
}

impl Edge {
    fn x_at(&self, y: f64) -> f64 {
        let t = (y - self.y0) / (self.y1 - self.y0);
        // Written so that it is exact at both ends.
        self.x0 * (1.0 - t) + self.x1 * t
    }
}

/// Edges that matter inside `region`, relative to its corner, sorted by `y0`.
fn collect_edges(
    region: PixelRect,
    lines: impl FnOnce(&mut dyn FnMut([f64; 2], [f64; 2])),
) -> Vec<Edge> {
    let (left, top) = (f64::from(region.left), f64::from(region.top));
    let (width, height) = (f64::from(region.width()), f64::from(region.height()));
    let mut edges = Vec::new();
    lines(&mut |a, b| {
        // Corners shared by two edges must stay shared, so all are rounded alike.
        let place = |[x, y]: [f64; 2]| [x - left, ((y - top) / Y_STEP).round() * Y_STEP];
        let (a, b) = (place(a), place(b));
        let (upper, lower, winding) = if a[1] < b[1] { (a, b, 1) } else { (b, a, -1) };
        let is_visible = upper[1] < lower[1] && lower[1] > 0.0 && upper[1] < height;
        // Edges on the right only affect pixels even further right. Edges on the
        // left are kept, because everything to their right may be inside.
        if is_visible && upper[0].min(lower[0]) < width {
            edges.push(Edge {
                x0: upper[0],
                y0: upper[1],
                x1: lower[0],
                y1: lower[1],
                winding,
            });
        }
    });
    edges.sort_unstable_by(|a, b| a.y0.total_cmp(&b.y0));
    edges
}

struct BandEdge {
    edge: Edge,
    /// Where the edge meets the top and the bottom of the current band.
    x_top: f64,
    x_bottom: f64,
}

/// Adds the area of a band that all `edges` span from `top` to `bottom`.
fn fill_band(edges: &mut [BandEdge], mut top: f64, bottom: f64, rule: FillRule, areas: &mut [f64]) {
    let end = bottom;
    let min_band = MIN_BAND.max(edges.len() as f64 / MAX_ROW_WORK);
    while top < end {
        edges.sort_unstable_by(|a, b| {
            let by_top = a.x_top.total_cmp(&b.x_top);
            by_top.then(a.x_bottom.total_cmp(&b.x_bottom))
        });
        // The first crossing is always between neighbors.
        let mut bottom = end;
        for pair in edges.windows(2) {
            let gap_top = pair[1].x_top - pair[0].x_top;
            let gap_end = pair[1].edge.x_at(end) - pair[0].edge.x_at(end);
            if gap_end < 0.0 {
                let crossing = top + (end - top) * gap_top / (gap_top - gap_end);
                bottom = bottom.min(crossing);
            }
        }
        bottom = bottom.max(top + min_band).min(end);
        for edge in &mut *edges {
            edge.x_bottom = edge.edge.x_at(bottom);
        }

        let mut winding = 0;
        for edge in &*edges {
            let was_inside = is_inside(winding, rule);
            winding += edge.edge.winding;
            let sign = match (was_inside, is_inside(winding, rule)) {
                (false, true) => 1.0,
                (true, false) => -1.0,
                _ => continue,
            };
            add_area(areas, edge.x_top, edge.x_bottom, sign * (bottom - top));
        }

        top = bottom;
        for edge in &mut *edges {
            edge.x_top = edge.x_bottom;
            edge.x_bottom = edge.edge.x_at(end);
        }
    }
}

fn is_inside(winding: i32, rule: FillRule) -> bool {
    match rule {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    }
}

/// Adds the area to the right of an edge going from `x0` to `x1` over `height`.
///
/// `areas` holds differences: summing it up from the left gives the coverage of
/// each pixel. Its last entry lies outside the row.
fn add_area(areas: &mut [f64], x0: f64, x1: f64, height: f64) {
    let width = (areas.len() - 1) as f64;
    let (mut left, right) = (x0.min(x1), x0.max(x1));
    let mut add = |x: f64, height: f64| {
        // An edge at `x` covers the rest of its own pixel and all later ones.
        let column = (x as usize).min(areas.len() - 2);
        let covered = 1.0 - (x - column as f64);
        areas[column] += height * covered;
        areas[column + 1] += height * (1.0 - covered);
    };
    if left >= width {
        return;
    }
    if left >= 0.0 && right <= left.floor() + 1.0 {
        // Inside one column, only the average position matters.
        return add((left + right) / 2.0, height);
    }
    let per_x = height / (right - left);
    if left < 0.0 {
        // The part left of the row covers the row completely.
        add(0.0, if right <= 0.0 { height } else { -left * per_x });
        left = 0.0;
    }
    let right = right.min(width);
    while left < right {
        let next = (left.floor() + 1.0).min(right);
        add((left + next) / 2.0, (next - left) * per_x);
        left = next;
    }
}
