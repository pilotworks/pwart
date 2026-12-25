//! Turns strokes into areas that the path rasterizer can fill.
//!
//! The usual way is to trace the outline of a stroke. That is hard to get right:
//! the inner side folds over itself in tight curves, and at cusps the outline
//! jumps. Instead, a stroke is put together from many small convex pieces: one for
//! every bit of the line, one for every corner and every end. All of them wind
//! the same way, so filling them with the non-zero rule gives exactly their union,
//! no matter how they overlap.
//!
//! Pieces are made in local space and only then transformed. A non-uniform scale
//! therefore distorts the pen as well, as it should.

use pwart_core::{Affine, Cap, Dash, Join, Path, PathElement, Point, Stroke};

use crate::{
    flatten::{TOLERANCE, curve_steps},
    mask::{PixelRect, WorkLimit},
};

type Vec2 = [f64; 2];

/// Halvings of a bit of curve that turns too much. A cusp turns by half a circle
/// however closely one looks, so there has to be an end.
const MAX_DEPTH: u32 = 10;

/// Contours with more dashes than this are drawn solid. They would look like a
/// gray line anyway, and take forever.
const MAX_DASHES: f64 = 100_000.0;

/// After this many edges, round shapes are drawn with as few as possible. Only
/// absurd strokes get there: a pen much larger than the screen, with thousands of
/// dashes. Anyone can put such a thing on a web page, so it must not take long.
const MAX_FINE_EDGES: usize = 500_000;

/// Calls `line` for the edges of an area that has to be filled with the non-zero
/// rule. They are in device space. Pieces that do not touch `visible` are left
/// out.
pub(crate) fn stroke_lines(
    path: &Path,
    stroke: &Stroke,
    transform: Affine,
    visible: PixelRect,
    limit: &WorkLimit,
    line: &mut dyn FnMut(Vec2, Vec2),
) {
    let mut stroker = Stroker::new(stroke, transform, visible, limit, line);
    let mut contour = Contour::default();
    let local = |p: Point| [f64::from(p.x), f64::from(p.y)];
    let mut start = [0.0; 2];
    let mut current = start;
    for element in path.elements() {
        limit.spend(1);
        if limit.is_spent() {
            return;
        }
        match *element {
            PathElement::MoveTo(p) => {
                stroker.finish_contour(&mut contour, false);
                start = local(p);
                current = start;
            }
            PathElement::LineTo(p) => {
                contour.add_line(current, local(p));
                current = local(p);
            }
            PathElement::QuadTo(p, q) => {
                // The same curve as a cubic.
                let (control, end) = (local(p), local(q));
                let toward = |from: Vec2| lerp(from, control, 2.0 / 3.0);
                let curve = [current, toward(current), toward(end), end];
                stroker.add_curve(&mut contour, curve);
                current = end;
            }
            PathElement::CubicTo(p, q, r) => {
                let curve = [current, local(p), local(q), local(r)];
                stroker.add_curve(&mut contour, curve);
                current = local(r);
            }
            PathElement::Close => {
                contour.add_line(current, start);
                stroker.finish_contour(&mut contour, true);
                current = start;
            }
        }
    }
    stroker.finish_contour(&mut contour, false);
}

/// A bit of the center line, short enough to be straight for all purposes.
#[derive(Clone, Copy)]
struct Bit {
    from: Vec2,
    to: Vec2,
    /// Unit vectors along the line at both ends. They differ in curves.
    from_direction: Vec2,
    to_direction: Vec2,
    /// Begins at a corner, as opposed to continuing a curve.
    starts_element: bool,
    /// Turns too much to be drawn as one piece, as at a cusp.
    is_sharp: bool,
}

impl Bit {
    fn length(&self) -> f64 {
        distance(self.from, self.to)
    }

    /// The part from `start` to `end`, both between 0 and 1.
    fn part(&self, start: f64, end: f64) -> Self {
        let direction = |t: f64| {
            if t <= 0.0 {
                self.from_direction
            } else if t >= 1.0 {
                self.to_direction
            } else if self.is_sharp {
                direction(self.from, self.to).unwrap_or(self.from_direction)
            } else {
                let mixed = lerp(self.from_direction, self.to_direction, t);
                normalize(mixed).unwrap_or(self.from_direction)
            }
        };
        Self {
            from: lerp(self.from, self.to, start),
            to: lerp(self.from, self.to, end),
            from_direction: direction(start),
            to_direction: direction(end),
            starts_element: self.starts_element && start <= 0.0,
            is_sharp: self.is_sharp,
        }
    }
}

#[derive(Default)]
struct Contour {
    bits: Vec<Bit>,
    /// A place that was drawn to without getting anywhere.
    dot: Option<Vec2>,
}

impl Contour {
    fn add_line(&mut self, from: Vec2, to: Vec2) {
        match direction(from, to) {
            Some(direction) => self.bits.push(Bit {
                from,
                to,
                from_direction: direction,
                to_direction: direction,
                starts_element: true,
                is_sharp: false,
            }),
            None => self.dot = Some(from),
        }
    }
}

/// Part of a contour with two ends.
enum Piece {
    Line(Vec<Bit>),
    /// A dash of length zero, and its direction.
    Dot(Vec2, Vec2),
}

struct Stroker<'a> {
    radius: f64,
    join: Join,
    cap: Cap,
    miter_limit: f64,
    dash: Option<&'a Dash>,
    transform: Affine,
    /// a, b, c, d, e, f
    matrix: [f64; 6],
    /// How much a single piece may turn, so that its chord stays within the
    /// tolerance of the round edge of the stroke.
    max_turn: f64,
    /// Size of the pen on screen, at least.
    device_radius: f64,
    /// left, top, right, bottom
    visible: [f64; 4],
    edges: usize,
    /// Where the last bit ends, from one side of the pen to the other. Not passed on
    /// yet, because the next bit usually begins with the same edge the other way
    /// round. Together they have no effect, but would take a lot of time.
    open_end: Option<(Vec2, Vec2)>,
    limit: &'a WorkLimit,
    line: &'a mut dyn FnMut(Vec2, Vec2),
}

impl<'a> Stroker<'a> {
    fn new(
        stroke: &'a Stroke,
        transform: Affine,
        visible: PixelRect,
        limit: &'a WorkLimit,
        line: &'a mut dyn FnMut(Vec2, Vec2),
    ) -> Self {
        let Affine { a, b, c, d, e, f } = transform;
        let matrix @ [a, b, c, d, ..] = [a, b, c, d, e, f].map(f64::from);
        let radius = f64::from(stroke.width) / 2.0;
        // At least as large as in any direction on screen.
        let device_radius = radius * a.hypot(b).hypot(c.hypot(d));
        // A chord over the angle `t` is `radius * t * t / 8` away from its arc.
        let max_turn = (8.0 * TOLERANCE / device_radius).sqrt().clamp(2e-3, 0.8);
        Self {
            radius,
            join: stroke.join,
            cap: stroke.cap,
            miter_limit: f64::from(stroke.miter_limit),
            dash: stroke.dash.as_ref(),
            transform,
            matrix,
            max_turn,
            device_radius,
            visible: [visible.left, visible.top, visible.right, visible.bottom].map(f64::from),
            edges: 0,
            open_end: None,
            limit,
            line,
        }
    }

    fn device_distance(&self, a: Vec2, b: Vec2) -> f64 {
        let [ma, mb, mc, md, ..] = self.matrix;
        let (x, y) = (b[0] - a[0], b[1] - a[1]);
        (ma * x + mc * y).hypot(mb * x + md * y)
    }

    // ---- From curves to bits

    fn add_curve(&self, contour: &mut Contour, curve: [Vec2; 4]) {
        let [p0, p1, p2, p3] = curve;
        // Where control points coincide, the next one gives the direction.
        let first = [p1, p2, p3].into_iter().find_map(|p| direction(p0, p));
        let last = [p2, p1, p0].into_iter().find_map(|p| direction(p, p3));
        let (Some(first), Some(last)) = (first, last) else {
            contour.dot = Some(p0);
            return;
        };
        let steps = curve_steps(curve, self.transform);
        let begin = contour.bits.len();
        let (mut from, mut from_direction) = (p0, first);
        for i in 1..=steps {
            let t0 = f64::from(i - 1) / f64::from(steps);
            let t1 = f64::from(i) / f64::from(steps);
            let (to, to_direction) = if i == steps {
                (p3, last)
            } else {
                let to = curve_point(curve, t1);
                (to, curve_direction(curve, t1).unwrap_or(from_direction))
            };
            let ends = [(t0, from, from_direction), (t1, to, to_direction)];
            self.add_bits(contour, curve, ends, 0);
            (from, from_direction) = (to, to_direction);
        }
        if let Some(bit) = contour.bits.get_mut(begin) {
            bit.starts_element = true;
        }
    }

    /// Adds the curve between two parameters, given with position and direction.
    /// Halves it until no bit turns too much.
    fn add_bits(
        &self,
        contour: &mut Contour,
        curve: [Vec2; 4],
        ends: [(f64, Vec2, Vec2); 2],
        depth: u32,
    ) {
        self.limit.spend(1);
        let [(t0, from, from_direction), (t1, to, to_direction)] = ends;
        let turns_too_much = turn(from_direction, to_direction).abs() > self.max_turn;
        let is_tiny = self.device_distance(from, to) < TOLERANCE && depth > 2;
        if turns_too_much && depth < MAX_DEPTH && !is_tiny {
            let t = (t0 + t1) / 2.0;
            let middle_direction = curve_direction(curve, t).unwrap_or(from_direction);
            let middle = (t, curve_point(curve, t), middle_direction);
            self.add_bits(contour, curve, [ends[0], middle], depth + 1);
            self.add_bits(contour, curve, [middle, ends[1]], depth + 1);
            return;
        }
        contour.bits.push(Bit {
            from,
            to,
            from_direction,
            to_direction,
            starts_element: false,
            is_sharp: turns_too_much,
        });
    }

    // ---- From bits to pieces

    fn finish_contour(&mut self, contour: &mut Contour, is_closed: bool) {
        let Contour { bits, dot } = std::mem::take(contour);
        if bits.is_empty() {
            if let Some(p) = dot {
                self.dot(p, [1.0, 0.0]);
            }
            return;
        }
        let pieces = self
            .dash
            .and_then(|dash| split_dashes(&bits, is_closed, dash));
        match pieces {
            None => self.draw_line(&bits, is_closed),
            Some(pieces) => {
                self.limit.spend(4 * pieces.len());
                for piece in pieces {
                    if self.limit.is_spent() {
                        return;
                    }
                    match piece {
                        Piece::Line(bits) => self.draw_line(&bits, false),
                        Piece::Dot(p, direction) => self.dot(p, direction),
                    }
                }
            }
        }
    }

    fn draw_line(&mut self, bits: &[Bit], is_closed: bool) {
        let (Some(first), Some(last)) = (bits.first(), bits.last()) else {
            return;
        };
        for bit in bits {
            // Each one becomes at least one polygon, which may turn out invisible.
            self.limit.spend(4);
            if self.limit.is_spent() {
                return;
            }
            self.draw_bit(bit);
        }
        self.close_end();
        for pair in bits.windows(2) {
            if pair[1].starts_element {
                self.draw_join(pair[1].from, pair[0].to_direction, pair[1].from_direction);
            }
        }
        if is_closed {
            self.draw_join(first.from, last.to_direction, first.from_direction);
        } else {
            self.draw_cap(first.from, negate(first.from_direction));
            self.draw_cap(last.to, last.to_direction);
        }
    }

    fn dot(&mut self, p: Vec2, direction: Vec2) {
        self.draw_cap(p, negate(direction));
        self.draw_cap(p, direction);
    }

    fn draw_bit(&mut self, bit: &Bit) {
        if bit.is_sharp {
            // Go straight, and let round corners cover the turns.
            let chord = direction(bit.from, bit.to).unwrap_or(bit.from_direction);
            self.draw_side_to_side(bit.from, bit.to, chord, chord);
            self.draw_round_join(bit.from, bit.from_direction, chord);
            self.draw_round_join(bit.to, chord, bit.to_direction);
        } else {
            let (from, to) = (bit.from_direction, bit.to_direction);
            self.draw_side_to_side(bit.from, bit.to, from, to);
        }
    }

    /// The area between the pen at one place and the pen at the next.
    fn draw_side_to_side(&mut self, from: Vec2, to: Vec2, start: Vec2, end: Vec2) {
        let (n0, n1) = (self.right(start), self.right(end));
        let corners = [add(from, n0), add(to, n1), sub(to, n1), sub(from, n0)];
        let [a, b, c, d] = corners;
        // On the inner side of a tight curve, the edge runs backwards. The two
        // halves then wind in opposite ways and have to be drawn one by one.
        if (area(&[a, b, c]) > 0.0) == (area(&[a, c, d]) > 0.0) {
            self.draw_quad(corners);
        } else {
            self.draw_polygon(&[a, b, c]);
            self.draw_polygon(&[a, c, d]);
        }
    }

    /// The part of a line between two positions of the pen. The corners are on the
    /// right side, twice, and then on the left side.
    fn draw_quad(&mut self, corners: [Vec2; 4]) {
        let is_reversed = area(&corners) < 0.0;
        let corners = corners.map(|p| self.to_device(p));
        if !self.is_visible(&corners, 0.0) {
            return;
        }
        self.edges += 2;
        let [a, b, c, d] = corners;
        let turned = |(p, q)| if is_reversed { (q, p) } else { (p, q) };
        for (p, q) in [(a, b), (c, d)].map(turned) {
            (self.line)(p, q);
        }
        let (p, q) = turned((d, a));
        if self.open_end == Some((q, p)) {
            self.open_end = None;
        } else {
            self.edges += 1;
            (self.line)(p, q);
        }
        self.close_end();
        self.open_end = Some(turned((b, c)));
    }

    fn close_end(&mut self) {
        if let Some((p, q)) = self.open_end.take() {
            self.edges += 1;
            (self.line)(p, q);
        }
    }

    fn draw_join(&mut self, p: Vec2, incoming: Vec2, outgoing: Vec2) {
        if self.join == Join::Round {
            return self.draw_round_join(p, incoming, outgoing);
        }
        let Some((a, b)) = self.outer_corners(incoming, outgoing) else {
            return;
        };
        // Length of the point, relative to the width.
        let cosine = dot(incoming, outgoing);
        let ratio = (2.0 / (1.0 + cosine)).sqrt();
        if self.join == Join::Miter && ratio <= self.miter_limit {
            let tip = scale(add(a, b), 1.0 / (1.0 + cosine));
            self.draw_polygon(&[p, add(p, a), add(p, tip), add(p, b)]);
        } else {
            self.draw_polygon(&[p, add(p, a), add(p, b)]);
        }
    }

    fn draw_round_join(&mut self, p: Vec2, incoming: Vec2, outgoing: Vec2) {
        if let Some((a, _)) = self.outer_corners(incoming, outgoing) {
            self.draw_arc(p, a, turn(incoming, outgoing));
        }
    }

    /// Where the outer edges of two lines end, relative to the corner between
    /// them. `None` if they go in the same direction.
    fn outer_corners(&self, incoming: Vec2, outgoing: Vec2) -> Option<(Vec2, Vec2)> {
        let angle = turn(incoming, outgoing);
        if angle == 0.0 {
            return None;
        }
        // The gap is on the right when turning left, and the other way round.
        let side = angle.signum();
        let corner = |direction| scale(self.right(direction), side);
        Some((corner(incoming), corner(outgoing)))
    }

    /// `direction` points away from the line.
    fn draw_cap(&mut self, p: Vec2, direction: Vec2) {
        let right = self.right(direction);
        match self.cap {
            Cap::Butt => {}
            Cap::Round => self.draw_arc(p, right, std::f64::consts::PI),
            Cap::Square => {
                let out = scale(direction, self.radius);
                let (a, b) = (add(p, right), sub(p, right));
                self.draw_polygon(&[a, add(a, out), add(b, out), b]);
            }
        }
    }

    /// Whether a piece with these corners, grown by `margin` pixels, could be seen.
    ///
    /// Pieces are closed, so one on the left has no effect on what is right of it.
    fn is_visible(&self, corners: &[Vec2], margin: f64) -> bool {
        let [left, top, right, bottom] = self.visible;
        let is_beyond = |test: &dyn Fn(Vec2) -> bool| corners.iter().all(|p| test(*p));
        !(is_beyond(&|p| p[0] + margin < left)
            || is_beyond(&|p| p[0] - margin > right)
            || is_beyond(&|p| p[1] + margin < top)
            || is_beyond(&|p| p[1] - margin > bottom))
    }

    /// A slice of the round pen, from `start` (relative to `center`) on.
    fn draw_arc(&mut self, center: Vec2, start: Vec2, angle: f64) {
        if !self.is_visible(&[self.to_device(center)], self.device_radius) {
            return;
        }
        let max_turn = if self.edges < MAX_FINE_EDGES {
            self.max_turn
        } else {
            1.0
        };
        let steps = (angle.abs() / max_turn).ceil().max(1.0) as u32;
        self.limit.spend(4 * steps as usize);
        let mut points = vec![center];
        points.extend((0..=steps).map(|i| {
            let (sin, cos) = (angle * f64::from(i) / f64::from(steps)).sin_cos();
            let [x, y] = start;
            add(center, [x * cos - y * sin, x * sin + y * cos])
        }));
        self.draw_polygon(&points);
    }

    /// Makes sure that all polygons wind the same way.
    fn draw_polygon(&mut self, points: &[Vec2]) {
        let is_reversed = area(points) < 0.0;
        let corners: Vec<Vec2> = points.iter().map(|p| self.to_device(*p)).collect();
        if !self.is_visible(&corners, 0.0) {
            return;
        }
        self.edges += corners.len();
        for i in 0..corners.len() {
            let (p, q) = (corners[i], corners[(i + 1) % corners.len()]);
            let (p, q) = if is_reversed { (q, p) } else { (p, q) };
            (self.line)(p, q);
        }
    }

    fn to_device(&self, [x, y]: Vec2) -> Vec2 {
        let [a, b, c, d, e, f] = self.matrix;
        [a * x + c * y + e, b * x + d * y + f]
    }

    /// From the center line to its right edge, seen along `direction`, with y
    /// pointing up.
    fn right(&self, [x, y]: Vec2) -> Vec2 {
        [y * self.radius, -x * self.radius]
    }
}

/// Cuts a contour into dashes. `None` if there is nothing to cut.
fn split_dashes(bits: &[Bit], is_closed: bool, dash: &Dash) -> Option<Vec<Piece>> {
    let lengths: Vec<f64> = dash.lengths.iter().map(|v| f64::from(*v)).collect();
    let period: f64 = lengths.iter().sum();
    let total: f64 = bits.iter().map(Bit::length).sum();
    if total / period * lengths.len() as f64 > MAX_DASHES {
        return None;
    }

    // Find the place in the pattern where the contour begins.
    let mut index = 0;
    let mut left = f64::from(dash.offset).rem_euclid(period);
    while left >= lengths[index] && index + 1 < lengths.len() {
        if left == 0.0 {
            break; // a dash of length zero, right at the beginning
        }
        left -= lengths[index];
        index += 1;
    }
    // Until the current dash or gap ends.
    let mut left = (lengths[index] - left).max(0.0);
    let is_dash = |index: usize| index.is_multiple_of(2);

    let begins_with_dash = is_dash(index);
    let mut pieces = Vec::new();
    let mut current: Vec<Bit> = Vec::new();
    let mut was_cut = false;
    for bit in bits {
        let length = bit.length();
        let mut position = 0.0;
        while left < length - position {
            let end = position + left;
            let (start, end_part) = (position / length, end / length);
            if is_dash(index) {
                if left > 0.0 {
                    current.push(bit.part(start, end_part));
                }
                if current.is_empty() {
                    let part = bit.part(end_part, 1.0);
                    pieces.push(Piece::Dot(part.from, part.from_direction));
                } else {
                    pieces.push(Piece::Line(std::mem::take(&mut current)));
                }
            }
            was_cut = true;
            position = end;
            index = (index + 1) % lengths.len();
            left = lengths[index];
        }
        if is_dash(index) && position < length {
            current.push(bit.part(position / length, 1.0));
        }
        left -= length - position;
    }
    if !was_cut {
        // One dash or one gap covers everything.
        return if begins_with_dash { None } else { Some(pieces) };
    }
    if !current.is_empty() {
        // On a closed contour, the last dash runs on into the first one.
        match pieces.first_mut() {
            Some(Piece::Line(first)) if is_closed && begins_with_dash => {
                current.append(first);
                *first = current;
            }
            _ => pieces.push(Piece::Line(current)),
        }
    }
    Some(pieces)
}

// ---- Vectors

fn add(a: Vec2, b: Vec2) -> Vec2 {
    [a[0] + b[0], a[1] + b[1]]
}

fn sub(a: Vec2, b: Vec2) -> Vec2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn scale(a: Vec2, factor: f64) -> Vec2 {
    a.map(|v| v * factor)
}

fn negate(a: Vec2) -> Vec2 {
    a.map(|v| -v)
}

fn dot(a: Vec2, b: Vec2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross(a: Vec2, b: Vec2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn lerp(a: Vec2, b: Vec2, t: f64) -> Vec2 {
    [0, 1].map(|i| a[i] * (1.0 - t) + b[i] * t)
}

fn distance(a: Vec2, b: Vec2) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

fn normalize(a: Vec2) -> Option<Vec2> {
    let length = a[0].hypot(a[1]);
    (length > 0.0 && length.is_finite()).then(|| a.map(|v| v / length))
}

/// Unit vector from one point to another, unless they are the same.
fn direction(a: Vec2, b: Vec2) -> Option<Vec2> {
    normalize(sub(b, a))
}

/// Signed angle between two unit vectors, from -pi to pi.
fn turn(a: Vec2, b: Vec2) -> f64 {
    cross(a, b).atan2(dot(a, b))
}

/// Twice the signed area of a polygon.
fn area(points: &[Vec2]) -> f64 {
    let origin = points[0];
    let relative = |p: Vec2| sub(p, origin);
    let pairs = points.windows(2);
    pairs.map(|p| cross(relative(p[0]), relative(p[1]))).sum()
}

fn curve_point([p0, p1, p2, p3]: [Vec2; 4], t: f64) -> Vec2 {
    let (a, b, c) = (lerp(p0, p1, t), lerp(p1, p2, t), lerp(p2, p3, t));
    lerp(lerp(a, b, t), lerp(b, c, t), t)
}

/// `None` where the curve stops for a moment, as at a cusp.
fn curve_direction([p0, p1, p2, p3]: [Vec2; 4], t: f64) -> Option<Vec2> {
    let (a, b, c) = (lerp(p0, p1, t), lerp(p1, p2, t), lerp(p2, p3, t));
    direction(lerp(a, b, t), lerp(b, c, t))
}

#[cfg(test)]
mod tests {
    use pwart_core::{FillRule, PathBuilder};

    use super::*;

    /// Number of edges for a line of the given length, with a 24 x 24 window.
    fn count_edges(y: f32, length: f32, stroke: &Stroke) -> usize {
        let mut builder = PathBuilder::new();
        builder
            .move_to(Point::new(0.0, y))
            .line_to(Point::new(length, y));
        let path = builder.finish(FillRule::NonZero);
        let mut count = 0;
        let visible = PixelRect::new(0, 0, 24, 24);
        let limit = WorkLimit::unlimited();
        stroke_lines(
            &path,
            stroke,
            Affine::IDENTITY,
            visible,
            &limit,
            &mut |_, _| count += 1,
        );
        count
    }

    #[test]
    fn only_visible_dashes_cost_anything() {
        let dots = Stroke::new(4.0)
            .with_cap(Cap::Round)
            .with_dash(&[0.0, 6.0], 0.0);
        let short = count_edges(12.0, 30.0, &dots);
        assert!(short > 0);
        assert_eq!(count_edges(12.0, 200_000.0, &dots), short);
        assert_eq!(count_edges(500.0, 200_000.0, &dots), 0);
    }

    /// A pen that covers the window from everywhere, so that nothing can be left
    /// out. Every dash has two round caps with hundreds of edges.
    #[test]
    fn absurd_strokes_have_a_limited_number_of_edges() {
        let huge = Stroke::new(1e6)
            .with_cap(Cap::Round)
            .with_dash(&[1.0, 1.0], 0.0);
        let count = count_edges(12.0, 90_000.0, &huge);
        assert!(count < 2 * MAX_FINE_EDGES, "{count}");
    }
}
