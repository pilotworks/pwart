//! Turns paths into coverage masks, with exact areas for any path.
//!
//! Summing up signed areas, as many font rasterizers do, is only right when no
//! contours overlap. Here, every row of pixels is cut into bands in which no two
//! edges cross. Inside a band the edges have a fixed order from left to right, so
//! counting windings along it tells which edges really separate inside from
//! outside. Only those contribute area.

use std::cell::Cell;

use pwart_core::{Affine, Cap, FillRule, Join, Path, Stroke};

use crate::{flatten::flatten_until, stroke::stroke_lines};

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

/// How much may be done for paths. Counts steps instead of time, so that the same
/// picture always looks the same. A step takes a few nanoseconds.
///
/// Any web page can contain a path that takes seconds, by accident or on purpose.
#[derive(Debug)]
pub struct WorkLimit {
    left: Cell<u64>,
}

impl WorkLimit {
    pub const fn new(steps: u64) -> Self {
        Self {
            left: Cell::new(steps),
        }
    }

    pub const fn unlimited() -> Self {
        Self::new(u64::MAX)
    }

    /// Steps that remain.
    pub fn left(&self) -> u64 {
        self.left.get()
    }

    /// Once this is true, whatever is going on should end soon. Its result is
    /// incomplete.
    pub fn is_spent(&self) -> bool {
        self.left() == 0
    }

    pub(crate) fn spend(&self, steps: usize) {
        self.left.set(self.left().saturating_sub(steps as u64));
    }
}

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

/// How far a stroke reaches from its line at most, in local units.
pub fn stroke_reach(stroke: &Stroke) -> f64 {
    let miter = match stroke.join {
        Join::Miter => f64::from(stroke.miter_limit),
        _ => 1.0,
    };
    let cap: f64 = if stroke.cap == Cap::Square { 2.0 } else { 1.0 };
    f64::from(stroke.width) / 2.0 * miter.max(cap.sqrt())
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
    let reach = stroke.map_or(0.0, stroke_reach);
    // A circle of that size becomes an ellipse with this extent.
    let (dx, dy) = (reach * a.hypot(c), reach * b.hypot(d));
    PixelRect::round_out(min[0] - dx, min[1] - dy, max[0] + dx, max[1] + dy)
}

/// Coverage of every pixel in `region`, 0 to 255, row by row. Fills the path, draws a
/// stroke along it, or both.
pub fn path_mask(
    path: &Path,
    stroke: Option<&Stroke>,
    transform: Affine,
    region: PixelRect,
) -> Vec<u8> {
    let limit = WorkLimit::unlimited();
    let mask = path_mask_within(path, stroke, transform, region, &limit);
    mask.unwrap_or_default()
}

/// Like `path_mask`, but `None` if that takes more work than allowed.
pub fn path_mask_within(
    path: &Path,
    stroke: Option<&Stroke>,
    transform: Affine,
    region: PixelRect,
    limit: &WorkLimit,
) -> Option<Vec<u8>> {
    let mut edges = Vec::new();
    if stroke.is_none_or(|stroke| stroke.fills) {
        collect_edges(region, limit, Area::Inside, &mut edges, |line| {
            flatten_until(path, transform, line, || limit.is_spent());
        });
    }
    if let Some(stroke) = stroke {
        collect_edges(region, limit, Area::Stroke, &mut edges, |line| {
            stroke_lines(path, stroke, transform, region, limit, line);
        });
    }
    let mask = fill_edges(region, path.fill_rule(), limit, edges);
    (!limit.is_spent()).then_some(mask)
}

/// Covers everything that is within any of the areas. `rule` is for `Area::Inside`.
fn fill_edges(
    region: PixelRect,
    rule: FillRule,
    limit: &WorkLimit,
    mut edges: Vec<Edge>,
) -> Vec<u8> {
    let (width, height) = (region.width() as usize, region.height() as usize);
    let mut mask = vec![0; width * height];
    if mask.is_empty() {
        return mask;
    }
    edges.sort_unstable_by(|a, b| a.y0.total_cmp(&b.y0));

    let mut next = 0;
    let mut active: Vec<Edge> = Vec::new();
    let mut breaks: Vec<f64> = Vec::new();
    let mut band: Vec<BandEdge> = Vec::new();
    let mut areas = vec![0.0; width + 1];
    for (row, pixels) in mask.chunks_exact_mut(width).enumerate() {
        // Summing up a pixel takes much less than a step.
        limit.spend(1 + width / 8);
        if limit.is_spent() {
            break;
        }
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
            limit.spend(active.len());
            if limit.is_spent() {
                break;
            }
            band.clear();
            let spanning = active
                .iter()
                .filter(|edge| edge.y0 <= pair[0] && edge.y1 >= pair[1]);
            band.extend(spanning.map(|edge| BandEdge {
                edge: *edge,
                x_top: edge.x_at(pair[0]),
                x_bottom: edge.x_at(pair[1]),
            }));
            fill_band(&mut band, pair[0], pair[1], rule, &mut areas, limit);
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

/// What an edge belongs to. Each area counts for itself how often its edges go around a
/// place. A path can go around in the other direction than its stroke, and with a common
/// number, they would cancel each other out.
#[derive(Clone, Copy)]
enum Area {
    /// Of the path itself, with its fill rule.
    Inside,
    /// Consists of overlapping pieces, and needs the non-zero rule.
    Stroke,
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
    area: Area,
}

impl Edge {
    fn x_at(&self, y: f64) -> f64 {
        let t = (y - self.y0) / (self.y1 - self.y0);
        // Written so that it is exact at both ends.
        self.x0 * (1.0 - t) + self.x1 * t
    }
}

/// Adds the edges that matter inside `region`, relative to its corner. `lines` passes
/// every edge of the area to the function it is given.
fn collect_edges(
    region: PixelRect,
    limit: &WorkLimit,
    area: Area,
    edges: &mut Vec<Edge>,
    lines: impl FnOnce(&mut dyn FnMut([f64; 2], [f64; 2])),
) {
    let (left, top) = (f64::from(region.left), f64::from(region.top));
    let (width, height) = (f64::from(region.width()), f64::from(region.height()));
    lines(&mut |a, b| {
        limit.spend(1);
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
                area,
            });
        }
    });
}

struct BandEdge {
    edge: Edge,
    /// Where the edge meets the top and the bottom of the current band.
    x_top: f64,
    x_bottom: f64,
}

/// Adds the area of a band that all `edges` span from `top` to `bottom`.
fn fill_band(
    edges: &mut [BandEdge],
    mut top: f64,
    bottom: f64,
    rule: FillRule,
    areas: &mut [f64],
    limit: &WorkLimit,
) {
    let end = bottom;
    let min_band = MIN_BAND.max(edges.len() as f64 / MAX_ROW_WORK);
    let mut outline: Vec<Outline> = Vec::new();
    let mut search = OutlineSearch::default();
    while top < end && !limit.is_spent() {
        // Several times through all edges, once for sorting them.
        limit.spend(4 * edges.len());
        edges.sort_unstable_by(|a, b| {
            let by_top = a.x_top.total_cmp(&b.x_top);
            by_top.then(a.x_bottom.total_cmp(&b.x_bottom))
        });
        // The first crossing is always between neighbors.
        let mut bottom = end;
        let mut crossings = 0;
        for pair in edges.windows(2) {
            let gap_top = pair[1].x_top - pair[0].x_top;
            let gap_end = pair[1].edge.x_at(end) - pair[0].edge.x_at(end);
            if gap_end < 0.0 {
                let crossing = top + (end - top) * gap_top / (gap_top - gap_end);
                bottom = bottom.min(crossing);
                crossings += 1;
            }
        }
        bottom = bottom.max(top + min_band).min(end);
        find_outline(edges.iter(), rule, &mut outline);
        if crossings >= MANY_CROSSINGS {
            let same = search.same_until(edges, top, end, rule, &outline, limit);
            bottom = bottom.max(same);
        }
        for edge in &mut *edges {
            edge.x_bottom = edge.edge.x_at(bottom);
        }
        for Outline { index, sign } in &outline {
            let edge = &edges[*index as usize];
            add_area(areas, edge.x_top, edge.x_bottom, sign * (bottom - top));
        }

        top = bottom;
        for edge in &mut *edges {
            edge.x_top = edge.x_bottom;
            edge.x_bottom = edge.edge.x_at(end);
        }
    }
}

/// An edge that separates inside from outside.
#[derive(Clone, Copy, PartialEq)]
struct Outline {
    /// Index of the edge in its band.
    index: u32,
    /// 1 if the inside is on the right, -1 if it is on the left.
    sign: f64,
}

/// `edges` go from left to right. Indices count them in this order.
fn find_outline<'a>(
    edges: impl Iterator<Item = &'a BandEdge>,
    rule: FillRule,
    outline: &mut Vec<Outline>,
) {
    outline.clear();
    let (mut path, mut stroke) = (0, 0);
    let mut was_inside = false;
    for (index, edge) in edges.enumerate() {
        match edge.edge.area {
            Area::Inside => path += edge.edge.winding,
            Area::Stroke => stroke += edge.edge.winding,
        }
        let is_inside = stroke != 0 || is_inside(path, rule);
        let sign = match (std::mem::replace(&mut was_inside, is_inside), is_inside) {
            (false, true) => 1.0,
            (true, false) => -1.0,
            _ => continue,
        };
        outline.push(Outline {
            index: index as u32,
            sign,
        });
    }
}

/// With this many neighbors that cross each other, it is worth finding out whether
/// that makes a difference.
const MANY_CROSSINGS: usize = 3;

/// Strokes consist of many pieces that overlap, so nearly all of their edges cross
/// deep inside, where it does not matter.
struct OutlineSearch {
    /// Where to begin: the distance that worked last time, or a bit more.
    height: f64,
    /// Edges by their position at the bottom, and their index.
    order: Vec<(f64, u32)>,
    outline: Vec<Outline>,
}

impl Default for OutlineSearch {
    fn default() -> Self {
        Self {
            height: Self::MAX_HEIGHT,
            order: Vec::new(),
            outline: Vec::new(),
        }
    }
}

impl OutlineSearch {
    /// A gap that opens and closes again in between is missed, so this has to be
    /// small.
    const MAX_HEIGHT: f64 = 1.0 / 8.0;
    /// Below, it is better to go from crossing to crossing.
    const MIN_HEIGHT: f64 = 1.0 / 256.0;

    /// Returns how far down the outline consists of the same edges as at the top,
    /// whatever the others do. `top` if that cannot be told easily.
    fn same_until(
        &mut self,
        edges: &[BandEdge],
        top: f64,
        end: f64,
        rule: FillRule,
        outline: &[Outline],
        limit: &WorkLimit,
    ) -> f64 {
        while self.height >= Self::MIN_HEIGHT {
            limit.spend(4 * edges.len());
            let bottom = (top + self.height).min(end);
            let indexed = (0..).zip(edges);
            self.order.clear();
            self.order
                .extend(indexed.map(|(index, edge)| (edge.edge.x_at(bottom), index)));
            self.order
                .sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let sorted = self.order.iter().map(|(_, index)| &edges[*index as usize]);
            find_outline(sorted, rule, &mut self.outline);
            let is_same = outline.len() == self.outline.len()
                && outline
                    .iter()
                    .zip(&self.outline)
                    .all(|(a, b)| a.sign == b.sign && a.index == self.order[b.index as usize].1);
            if is_same {
                self.height = (self.height * 2.0).min(Self::MAX_HEIGHT);
                return bottom;
            }
            self.height /= 2.0;
        }
        self.height = 4.0 * Self::MIN_HEIGHT;
        top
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
