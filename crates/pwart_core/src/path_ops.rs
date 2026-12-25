//! Union, intersection and difference of the areas inside of paths.
//!
//! 1. Curves are divided into short lines, and all points are rounded to a grid of whole
//!    numbers. From there on, every decision is exact. With floating point numbers, two
//!    tests could contradict each other, and the result would have holes.
//! 2. Lines are cut wherever they meet, until they only touch at their ends.
//! 3. For each line, the winding numbers on both sides say whether it separates inside from
//!    outside. Only those that do are kept.
//! 4. The remaining lines are connected to contours. Each still knows which part of which
//!    curve it came from, so those that belong together become a curve again.
//!
//! Curves therefore stay curves. Where two of them cross, the exact place is found with a
//! few steps of Newton's method.

use std::{collections::HashMap, fmt};

use crate::{FillRule, Path, PathBuilder, PathElement, Point};

/// How to combine two areas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PathOp {
    /// Inside of any of them.
    Union,
    /// Inside of both.
    Intersect,
    /// Inside of the first, but not of the second.
    Difference,
    /// Inside of exactly one.
    Xor,
}

/// Why paths could not be combined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PathError {
    /// A coordinate is NaN or infinite.
    NotFinite,
    /// There are too many places where lines cross. This would take very long.
    TooComplex,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotFinite => "a path has a coordinate that is NaN or infinite",
            Self::TooComplex => "the paths cross in too many places",
        })
    }
}

impl std::error::Error for PathError {}

/// The largest coordinate in the grid. Products of differences still fit into 64 bits.
const GRID_SIZE: f64 = (1_u64 << 27) as f64;

/// How far lines may stray from a curve, compared to its size.
const CURVE_TOLERANCE: f64 = 1.0 / 2000.0;
const MAX_STEPS: f64 = 64.0;

/// Protect against paths that would take forever.
const MAX_LINES: usize = 1_000_000;
const MAX_COMPARISONS: usize = 200_000_000;

/// Rounding moves lines a little, which can make new ones meet. That settles quickly.
const MAX_ROUNDS: usize = 12;

/// Lines that cross this close to the end of one of them meet there instead.
const MAX_SNAP: i64 = 2;

type Vec2 = [f64; 2];
type GridPoint = [i64; 2];

impl Path {
    /// Combines the areas inside of two paths. Curves stay curves, and where the outline
    /// does not change, neither do its points.
    ///
    /// The result has no overlaps, so both fill rules mean the same for it. Open contours
    /// count as closed.
    pub fn combine(&self, other: &Self, op: PathOp) -> Result<Self, PathError> {
        if !self.is_finite() || !other.is_finite() {
            return Err(PathError::NotFinite);
        }
        let mut arrangement = Arrangement::new([self, other]);
        arrangement.cut().ok_or(PathError::TooComplex)?;
        let is_inside = |winding: [i32; 2]| {
            let [a, b] =
                [(self, winding[0]), (other, winding[1])].map(|(path, winding)| {
                    match path.fill_rule() {
                        FillRule::NonZero => winding != 0,
                        FillRule::EvenOdd => winding % 2 != 0,
                    }
                });
            match op {
                PathOp::Union => a || b,
                PathOp::Intersect => a && b,
                PathOp::Difference => a && !b,
                PathOp::Xor => a != b,
            }
        };
        let borders = arrangement.borders(is_inside);
        Ok(arrangement.connect(borders))
    }

    /// The same area without any overlaps, such as before drawing its outline.
    pub fn simplified(&self) -> Result<Self, PathError> {
        let nothing = PathBuilder::new().finish(FillRule::NonZero);
        self.combine(&nothing, PathOp::Union)
    }
}

/// A line or curve of the input.
struct Segment {
    /// The first `degree + 1` are used.
    points: [Vec2; 4],
    degree: usize,
}

impl Segment {
    fn at(&self, t: f64) -> Vec2 {
        let mut points = self.points;
        for count in (1..=self.degree).rev() {
            for i in 0..count {
                points[i] = lerp(points[i], points[i + 1], t);
            }
        }
        points[0]
    }

    fn derivative(&self, t: f64) -> Vec2 {
        let degree = self.degree as f64;
        let mut points = [[0.0; 2]; 4];
        for (point, ends) in points
            .iter_mut()
            .zip(self.points.windows(2))
            .take(self.degree)
        {
            *point = [0, 1].map(|k| (ends[1][k] - ends[0][k]) * degree);
        }
        let hodograph = Self {
            points,
            degree: self.degree - 1,
        };
        hodograph.at(t)
    }

    /// The part between two parameters, which can also go backwards.
    fn part(&self, from: f64, to: f64) -> Self {
        // Each control point of a part is the blossom of the curve at a mix of both
        // parameters: de Casteljau with another parameter at each level.
        let mut result = [[0.0; 2]; 4];
        for (index, target) in result.iter_mut().enumerate().take(self.degree + 1) {
            let mut points = self.points;
            for level in 0..self.degree {
                let t = if level < index { to } else { from };
                for i in 0..self.degree - level {
                    points[i] = lerp(points[i], points[i + 1], t);
                }
            }
            *target = points[0];
        }
        Self {
            points: result,
            degree: self.degree,
        }
    }

    /// Parameters at which lines are close enough to it.
    fn steps(&self) -> u32 {
        let points = &self.points[..=self.degree];
        let size = |k: usize| {
            let values = points.iter().map(|p| p[k]);
            values.clone().fold(f64::MIN, f64::max) - values.fold(f64::MAX, f64::min)
        };
        let bends = points.windows(3).map(|p| {
            let second = [0, 1].map(|k| p[0][k] - 2.0 * p[1][k] + p[2][k]);
            second[0].hypot(second[1])
        });
        let bend = bends.fold(0.0, f64::max);
        let tolerance = CURVE_TOLERANCE * size(0).max(size(1));
        if bend == 0.0 || tolerance == 0.0 {
            return 1;
        }
        // The error of `n` steps is at most `degree * (degree - 1) * bend / (8 * n * n)`.
        let factor = (self.degree * (self.degree - 1)) as f64 / 8.0;
        (factor * bend / tolerance)
            .sqrt()
            .ceil()
            .clamp(1.0, MAX_STEPS) as u32
    }
}

/// Part of a segment, as a straight line on the grid.
#[derive(Clone, Copy, Debug)]
struct Line {
    from: GridPoint,
    to: GridPoint,
    segment: u32,
    /// Parameters of the segment at both ends.
    range: Vec2,
    /// 0 for the first path, 1 for the second.
    path: usize,
}

/// One or several lines in the same place.
struct Border {
    /// From the top to the bottom, or from left to right if it is horizontal.
    ends: [GridPoint; 2],
    /// How the winding numbers change across it: from left to right, or from top to bottom.
    change: [i32; 2],
    segment: u32,
    range: Vec2,
}

struct Arrangement {
    segments: Vec<Segment>,
    lines: Vec<Line>,
    /// From paths to the grid. A power of two, so that most coordinates stay exact.
    scale: f64,
    /// Points of the input. They come out exactly as they went in.
    known: HashMap<GridPoint, Point>,
}

impl Arrangement {
    fn new(paths: [&Path; 2]) -> Self {
        let bounds = paths.map(Path::bounds);
        let all = bounds
            .iter()
            .flat_map(|r| [r.left, r.top, r.right, r.bottom]);
        let largest = all.map(|v| f64::from(v.abs())).fold(0.0, f64::max);
        let exponent = (GRID_SIZE / largest.max(f64::from(f32::MIN_POSITIVE))).log2();
        let mut result = Self {
            segments: Vec::new(),
            lines: Vec::new(),
            scale: exponent.floor().exp2(),
            known: HashMap::new(),
        };
        for (index, path) in paths.into_iter().enumerate() {
            result.add(path, index);
        }
        result
    }

    fn add(&mut self, path: &Path, index: usize) {
        let (mut start, mut current) = (Point::default(), Point::default());
        for element in path.elements() {
            match *element {
                PathElement::MoveTo(p) => {
                    self.add_segment(&[current, start], index);
                    (start, current) = (p, p);
                }
                PathElement::LineTo(p) => {
                    self.add_segment(&[current, p], index);
                    current = p;
                }
                PathElement::QuadTo(p1, p2) => {
                    self.add_segment(&[current, p1, p2], index);
                    current = p2;
                }
                PathElement::CubicTo(p1, p2, p3) => {
                    self.add_segment(&[current, p1, p2, p3], index);
                    current = p3;
                }
                PathElement::Close => {
                    self.add_segment(&[current, start], index);
                    current = start;
                }
            }
        }
        self.add_segment(&[current, start], index);
    }

    fn add_segment(&mut self, given: &[Point], path: usize) {
        let mut points = [[0.0; 2]; 4];
        for (to, p) in points.iter_mut().zip(given) {
            *to = [f64::from(p.x), f64::from(p.y)];
        }
        let segment = Segment {
            points,
            degree: given.len() - 1,
        };
        for end in [given[0], given[given.len() - 1]] {
            let place = self.round([f64::from(end.x), f64::from(end.y)]);
            self.known.entry(place).or_insert(end);
        }
        let steps = segment.steps();
        let mut from = (0.0, self.round(points[0]));
        for i in 1..=steps {
            let t = f64::from(i) / f64::from(steps);
            let to = (t, self.round(segment.at(t)));
            if from.1 != to.1 {
                self.lines.push(Line {
                    from: from.1,
                    to: to.1,
                    segment: self.segments.len() as u32,
                    range: [from.0, to.0],
                    path,
                });
                from = to;
            }
        }
        self.segments.push(segment);
    }

    fn round(&self, p: Vec2) -> GridPoint {
        p.map(|v| (v * self.scale).round() as i64)
    }

    // ---- Step 2: cut lines where they meet

    fn cut(&mut self) -> Option<()> {
        for _ in 0..MAX_ROUNDS {
            let mut cuts = self.meetings()?;
            if cuts.is_empty() {
                break;
            }
            cuts.sort_unstable();
            cuts.dedup();
            let mut lines = Vec::with_capacity(self.lines.len() + cuts.len());
            let mut cuts = cuts.into_iter().peekable();
            for (index, line) in self.lines.iter().enumerate() {
                let mut places = Vec::new();
                while let Some((_, place)) = cuts.next_if(|(i, _)| *i == index) {
                    places.push(place);
                }
                divide(line, &places, &mut lines);
            }
            if lines.len() > MAX_LINES {
                return None;
            }
            self.lines = lines;
        }
        Some(())
    }

    /// Index of a line, and where it has to be cut. `None` if that takes too long.
    fn meetings(&self) -> Option<Vec<(usize, GridPoint)>> {
        let low = |index: usize, axis: usize| {
            let line = &self.lines[index];
            line.from[axis].min(line.to[axis])
        };
        let high = |index: usize, axis: usize| {
            let line = &self.lines[index];
            line.from[axis].max(line.to[axis])
        };
        let bands = Bands::new(self.lines.iter().map(|line| [line.from, line.to]), 1);
        let mut cuts = Vec::new();
        let mut comparisons = 0;
        for (band, mut order) in bands.content.into_iter().enumerate() {
            // Goes from left to right, and only compares lines that share some x.
            order.sort_unstable_by_key(|index| low(*index as usize, 0));
            let mut active: Vec<usize> = Vec::new();
            for index in order {
                let index = index as usize;
                active.retain(|other| high(*other, 0) >= low(index, 0));
                comparisons += active.len();
                if comparisons > MAX_COMPARISONS || cuts.len() > MAX_LINES {
                    return None;
                }
                for other in &active {
                    // Two lines can share several bands. Only the first of them counts.
                    let top = low(index, 1).max(low(*other, 1));
                    let bottom = high(index, 1).min(high(*other, 1));
                    if top <= bottom && band as i64 == (top - bands.start) / bands.size {
                        let lines = [&self.lines[index], &self.lines[*other]];
                        meet([index, *other], lines, &mut cuts);
                    }
                }
                active.push(index);
            }
        }
        Some(cuts)
    }

    // ---- Step 3: find what separates inside from outside

    /// Those lines, with the inside always on the same side: on the right for someone who
    /// walks along them.
    fn borders(&self, is_inside: impl Fn([i32; 2]) -> bool) -> Vec<Line> {
        let borders = self.merged();
        // For lines that are horizontal, a ray goes up. For all others, it goes left.
        let rows = Bands::new(borders.iter().map(|border| border.ends), 1);
        let columns = Bands::new(borders.iter().map(|border| border.ends), 0);
        let mut result = Vec::new();
        for border in &borders {
            let [a, b] = border.ends;
            let is_horizontal = a[1] == b[1];
            let bands = if is_horizontal { &columns } else { &rows };
            let before = bands.winding(&borders, [a[0] + b[0], a[1] + b[1]]);
            let after = [0, 1].map(|i| before[i] + border.change[i]);
            let (is_before, is_after) = (is_inside(before), is_inside(after));
            if is_before == is_after {
                continue;
            }
            let is_forward = is_before != is_horizontal;
            let ([from, to], [t0, t1]) = (border.ends, border.range);
            result.push(Line {
                from: if is_forward { from } else { to },
                to: if is_forward { to } else { from },
                segment: border.segment,
                range: if is_forward { [t0, t1] } else { [t1, t0] },
                path: 0,
            });
        }
        result
    }

    /// Replaces lines in the same place by a single one.
    fn merged(&self) -> Vec<Border> {
        let mut borders: Vec<Border> = self
            .lines
            .iter()
            .map(|line| {
                let is_horizontal = line.from[1] == line.to[1];
                let is_forward = (line.from[1], line.from[0]) < (line.to[1], line.to[0]);
                let mut change = [0; 2];
                // Contours that go clockwise wind once around their inside.
                change[line.path] = if is_forward == is_horizontal { 1 } else { -1 };
                let [t0, t1] = line.range;
                Border {
                    ends: if is_forward {
                        [line.from, line.to]
                    } else {
                        [line.to, line.from]
                    },
                    change,
                    segment: line.segment,
                    range: if is_forward { [t0, t1] } else { [t1, t0] },
                }
            })
            .collect();
        // Always prefers the same segment, so that its parts can be put together again.
        borders.sort_by_key(|border| (border.ends, border.segment));
        borders.dedup_by(|next, first| {
            let is_same = next.ends == first.ends;
            if is_same {
                for (sum, change) in first.change.iter_mut().zip(next.change) {
                    *sum += change;
                }
            }
            is_same
        });
        borders.retain(|border| border.change != [0; 2]);
        borders
    }

    // ---- Step 4: connect lines to contours

    fn connect(&self, borders: Vec<Line>) -> Path {
        let mut leaving: HashMap<GridPoint, Vec<usize>> = HashMap::new();
        for (index, line) in borders.iter().enumerate() {
            leaving.entry(line.from).or_default().push(index);
        }
        let mut is_used = vec![false; borders.len()];
        let mut builder = PathBuilder::new();
        for first in 0..borders.len() {
            if is_used[first] {
                continue;
            }
            is_used[first] = true;
            let mut contour = vec![borders[first]];
            let mut last = borders[first];
            while last.to != borders[first].from {
                let next = leaving.get(&last.to).into_iter().flatten().copied();
                // Where several contours touch, turn right as far as possible. The inside is
                // there, so this never crosses another contour.
                let next = next.filter(|index| !is_used[*index]).min_by(|a, b| {
                    let angle = |index: usize| left_turn(&last, &borders[index]);
                    angle(*a).total_cmp(&angle(*b))
                });
                // Can only be missing after `MAX_ROUNDS`. Closing the gap is then the best
                // that can be done.
                let Some(next) = next else { break };
                is_used[next] = true;
                last = borders[next];
                contour.push(last);
            }
            self.add_contour(&contour, &mut builder);
        }
        builder.finish(FillRule::NonZero)
    }

    fn add_contour(&self, lines: &[Line], builder: &mut PathBuilder) {
        // Begin where something ends, not in the middle of a curve.
        let count = lines.len();
        let begin =
            (0..count).find(|i| !self.continues(&lines[(i + count - 1) % count], &lines[*i]));
        let mut runs: Vec<Line> = Vec::new();
        for i in 0..count {
            let line = lines[(begin.unwrap_or(0) + i) % count];
            match runs.last_mut() {
                Some(run) if self.continues(run, &line) => {
                    run.to = line.to;
                    run.range[1] = line.range[1];
                }
                _ => runs.push(line),
            }
        }
        let mut corners: Vec<Point> = runs.iter().map(|run| self.point(run.from)).collect();
        for next in 0..runs.len() {
            let previous = (next + runs.len() - 1) % runs.len();
            let ends = [
                (runs[previous].segment, runs[previous].range[1]),
                (runs[next].segment, runs[next].range[0]),
            ];
            if let Some((point, [t, u])) = self.exact_crossing(ends) {
                corners[next] = point;
                runs[previous].range[1] = t;
                runs[next].range[0] = u;
            }
        }
        builder.move_to(corners[0]);
        for (index, run) in runs.iter().enumerate() {
            let end = corners[(index + 1) % corners.len()];
            let segment = &self.segments[run.segment as usize];
            let part = segment.part(run.range[0], run.range[1]);
            let point = |p: Vec2| Point::new(p[0] as f32, p[1] as f32);
            match segment.degree {
                1 if index + 1 == runs.len() => {} // `close` does it
                1 => {
                    builder.line_to(end);
                }
                2 => {
                    builder.quad_to(point(part.points[1]), end);
                }
                _ => {
                    builder.cubic_to(point(part.points[1]), point(part.points[2]), end);
                }
            }
        }
        builder.close();
    }

    /// Whether `next` is the rest of what `line` is a part of.
    fn continues(&self, line: &Line, next: &Line) -> bool {
        if line.segment == next.segment {
            let goes_up = |l: &Line| l.range[1] > l.range[0];
            return (line.range[1] - next.range[0]).abs() < 1e-9 && goes_up(line) == goes_up(next);
        }
        let is_straight = |l: &Line| self.segments[l.segment as usize].degree == 1;
        let (a, b) = (
            difference(line.to, line.from),
            difference(next.to, next.from),
        );
        is_straight(line) && is_straight(next) && cross(a, b) == 0 && a[0] * b[0] + a[1] * b[1] > 0
    }

    fn point(&self, place: GridPoint) -> Point {
        let value = |v: i64| (v as f64 / self.scale) as f32;
        let known = self.known.get(&place).copied();
        known.unwrap_or_else(|| Point::new(value(place[0]), value(place[1])))
    }

    /// Where two segments cross, close to the given parameters. `None` if at least one of
    /// them simply ends there, or if the lines are exact already.
    fn exact_crossing(&self, ends: [(u32, f64); 2]) -> Option<(Point, Vec2)> {
        let [a, b] = ends.map(|(segment, _)| &self.segments[segment as usize]);
        let begin = ends.map(|(_, t)| t);
        let is_inside = |t: f64| t > 1e-9 && t < 1.0 - 1e-9;
        if a.degree + b.degree == 2 || !begin.into_iter().all(is_inside) {
            return None;
        }
        let [mut t, mut u] = begin;
        for _ in 0..8 {
            let (p, q) = (a.at(t), b.at(u));
            let gap = [q[0] - p[0], q[1] - p[1]];
            let (dp, dq) = (a.derivative(t), b.derivative(u));
            let determinant = dp[1] * dq[0] - dp[0] * dq[1];
            t += (gap[1] * dq[0] - gap[0] * dq[1]) / determinant;
            u += (dp[0] * gap[1] - dp[1] * gap[0]) / determinant;
        }
        let (p, q) = (a.at(t), b.at(u));
        // It must not run away to another crossing. The lines were close already.
        let max = 2.0 / 14.0;
        let is_close = (t - begin[0]).abs() < max && (u - begin[1]).abs() < max;
        let has_arrived = (p[0] - q[0]).hypot(p[1] - q[1]) * self.scale < 1.0;
        let is_usable = is_close && has_arrived && is_inside(t) && is_inside(u);
        is_usable.then(|| (Point::new(p[0] as f32, p[1] as f32), [t, u]))
    }
}

/// Lines by where they are along one axis, for finding those that share a place there.
struct Bands {
    axis: usize,
    start: i64,
    size: i64,
    /// Indices of all lines that touch each band.
    content: Vec<Vec<u32>>,
}

impl Bands {
    fn new(lines: impl Iterator<Item = [GridPoint; 2]> + Clone, axis: usize) -> Self {
        let ranges = lines.map(|[a, b]| (a[axis].min(b[axis]), a[axis].max(b[axis])));
        let (mut start, mut end) = (i64::MAX, i64::MIN);
        let (mut count, mut length) = (0, 0);
        for (low, high) in ranges.clone() {
            (start, end) = (start.min(low), end.max(high));
            count += 1;
            length += high - low;
        }
        if count == 0 {
            (start, end, count) = (0, 0, 1);
        }
        // Narrow, but not so narrow that long lines would be in very many of them.
        let size = ((end - start) / 1024).max(length / (4 * count)) + 1;
        let mut content = vec![Vec::new(); ((end - start) / size) as usize + 1];
        for (index, (low, high)) in ranges.enumerate() {
            for band in (low - start) / size..=(high - start) / size {
                content[band as usize].push(index as u32);
            }
        }
        Self {
            axis,
            start,
            size,
            content,
        }
    }

    /// Winding numbers right before a point with doubled coordinates: on its left, or above
    /// it. Adds up what a ray crosses on its way there.
    fn winding(&self, borders: &[Border], doubled: GridPoint) -> [i32; 2] {
        let axis = self.axis;
        let band = (doubled[axis].div_euclid(2) - self.start) / self.size;
        let mut sum = [0; 2];
        for index in &self.content[band as usize] {
            let border = &borders[*index as usize];
            let is_swapped = border.ends[0][axis] > border.ends[1][axis];
            let [mut low, mut high] = border.ends;
            if is_swapped {
                (low, high) = (high, low);
            }
            // One end counts and the other does not, or corners would count twice.
            if doubled[axis] < 2 * low[axis] || doubled[axis] >= 2 * high[axis] {
                continue;
            }
            let along = difference(high, low);
            let to_point = [doubled[0] - 2 * low[0], doubled[1] - 2 * low[1]];
            let side = cross(along, to_point);
            let is_before = if axis == 1 { side < 0 } else { side > 0 };
            if !is_before {
                continue;
            }
            // `change` is for going right, except for horizontal lines. Going down through
            // the same line is the opposite, unless it leans the other way.
            let is_horizontal = border.ends[0][1] == border.ends[1][1];
            let sign = if axis == 1 || is_horizontal || is_swapped {
                1
            } else {
                -1
            };
            for (sum, change) in sum.iter_mut().zip(border.change) {
                *sum += sign * change;
            }
        }
        sum
    }
}

/// Notes where two lines have to be cut so that they only touch at their ends.
fn meet(indices: [usize; 2], [a, b]: [&Line; 2], cuts: &mut Vec<(usize, GridPoint)>) {
    let side =
        |line: &Line, p: GridPoint| cross(difference(line.to, line.from), difference(p, line.from));
    let sides = [
        side(b, a.from),
        side(b, a.to),
        side(a, b.from),
        side(a, b.to),
    ];
    let [a0, a1, b0, b1] = sides.map(i64::signum);
    let mut cut = |which: usize, place: GridPoint| {
        let line = [a, b][which];
        if place != line.from && place != line.to {
            cuts.push((indices[which], place));
        }
    };
    if a0 * a1 < 0 && b0 * b1 < 0 {
        let t = sides[0] as f64 / (sides[0] as f64 - sides[1] as f64);
        let place = [0, 1].map(|k| {
            let (from, to) = (a.from[k] as f64, a.to[k] as f64);
            // Exact for lines along an axis, which would otherwise begin to lean.
            if b.from[k] == b.to[k] {
                b.from[k]
            } else {
                (from + (to - from) * t).round() as i64
            }
        });
        // A new point right next to an old one would leave a tiny line between them, which
        // meets others again, one step farther in every round.
        let near = |p: &GridPoint| (0..2).all(|k| (p[k] - place[k]).abs() <= MAX_SNAP);
        let ends = [a.from, a.to, b.from, b.to];
        let place = ends.into_iter().find(near).unwrap_or(place);
        cut(0, place);
        cut(1, place);
        return;
    }
    // One ends on the other. This includes lines that lie on top of each other.
    let is_within = |line: &Line, p: GridPoint| {
        (0..2).all(|k| {
            let (from, to) = (line.from[k], line.to[k]);
            (from.min(to)..=from.max(to)).contains(&p[k])
        })
    };
    for (which, place, sign) in [
        (1, a.from, a0),
        (1, a.to, a1),
        (0, b.from, b0),
        (0, b.to, b1),
    ] {
        if sign == 0 && is_within([a, b][which], place) {
            cut(which, place);
        }
    }
}

/// Splits a line at some places, which are on it except for rounding.
fn divide(line: &Line, places: &[GridPoint], result: &mut Vec<Line>) {
    let along = difference(line.to, line.from).map(|v| v as f64);
    let length = along[0] * along[0] + along[1] * along[1];
    let fraction = |p: GridPoint| {
        let offset = difference(p, line.from);
        (offset[0] as f64 * along[0] + offset[1] as f64 * along[1]) / length
    };
    let mut places: Vec<_> = places.iter().map(|p| (fraction(*p), *p)).collect();
    places.sort_by(|a, b| a.0.total_cmp(&b.0));
    let parameter = |fraction: f64| {
        let [t0, t1] = line.range;
        t0 + (t1 - t0) * fraction.clamp(0.0, 1.0)
    };
    let mut from = (line.from, line.range[0]);
    let ends = places.into_iter().map(|(f, p)| (p, parameter(f)));
    for to in ends.chain([(line.to, line.range[1])]) {
        if to.0 != from.0 {
            result.push(Line {
                from: from.0,
                to: to.0,
                range: [from.1, to.1],
                ..*line
            });
        }
        from = to;
    }
}

/// How far one has to turn left to go on with `next`, from the sharpest turn to the right
/// on. Between 0 and a full turn.
fn left_turn(line: &Line, next: &Line) -> f64 {
    let back = difference(line.from, line.to).map(|v| v as f64);
    let onward = difference(next.to, next.from).map(|v| v as f64);
    // With y pointing down, angles grow clockwise.
    let angle = back[1].atan2(back[0]) - onward[1].atan2(onward[0]);
    angle.rem_euclid(std::f64::consts::TAU)
}

fn difference(a: GridPoint, b: GridPoint) -> GridPoint {
    [a[0] - b[0], a[1] - b[1]]
}

fn cross(a: GridPoint, b: GridPoint) -> i64 {
    a[0] * b[1] - a[1] * b[0]
}

/// Exact at both ends.
fn lerp(a: Vec2, b: Vec2, t: f64) -> Vec2 {
    [0, 1].map(|k| a[k] * (1.0 - t) + b[k] * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RRect, Rect};

    fn rect(left: f32, top: f32, right: f32, bottom: f32) -> Path {
        Path::from_rrect(&RRect::uniform(
            Rect::from_ltrb(left, top, right, bottom),
            0.0,
        ))
    }

    fn circle(x: f32, y: f32, radius: f32) -> Path {
        let rect = Rect::from_ltrb(x - radius, y - radius, x + radius, y + radius);
        Path::from_rrect(&RRect::uniform(rect, radius))
    }

    fn points(path: &Path) -> Vec<(f32, f32)> {
        let mut points: Vec<_> = path
            .elements()
            .iter()
            .filter_map(|element| match element {
                PathElement::MoveTo(p) | PathElement::LineTo(p) => Some((p.x, p.y)),
                _ => None,
            })
            .collect();
        points.sort_by(|a, b| a.partial_cmp(b).unwrap());
        points
    }

    #[test]
    fn rects_keep_their_exact_corners() {
        let (a, b) = (rect(0.1, 0.2, 10.3, 10.4), rect(5.5, 5.6, 20.7, 20.8));
        let both = a.combine(&b, PathOp::Intersect).unwrap();
        assert_eq!(
            points(&both),
            [(5.5, 5.6), (5.5, 10.4), (10.3, 5.6), (10.3, 10.4)]
        );
        let either = a.combine(&b, PathOp::Union).unwrap();
        assert_eq!(points(&either).len(), 8);
        let first = a.combine(&b, PathOp::Difference).unwrap();
        assert_eq!(points(&first).len(), 6);
    }

    #[test]
    fn neighbors_merge_without_a_seam() {
        let joined = rect(0.0, 0.0, 5.0, 5.0).combine(&rect(5.0, 0.0, 9.0, 5.0), PathOp::Union);
        let corners = points(&joined.unwrap());
        assert_eq!(corners, [(0.0, 0.0), (0.0, 5.0), (9.0, 0.0), (9.0, 5.0)]);
    }

    #[test]
    fn a_path_and_itself() {
        let shape = circle(5.0, 5.0, 4.0);
        let result = |op| shape.combine(&shape, op).unwrap();
        assert!(result(PathOp::Difference).is_empty());
        assert!(result(PathOp::Xor).is_empty());
        // Four curves, as before.
        for op in [PathOp::Union, PathOp::Intersect] {
            assert_eq!(result(op).elements().len(), 6, "{op:?}");
        }
    }

    /// Two circles cross at a place that is easy to compute.
    #[test]
    fn curves_cross_at_the_exact_place() {
        let (a, b) = (circle(0.0, 0.0, 5.0), circle(6.0, 0.0, 5.0));
        let lens = a.combine(&b, PathOp::Intersect).unwrap();
        let ends = lens.elements().iter().filter_map(|element| match element {
            PathElement::CubicTo(_, _, p) => Some(*p),
            _ => None,
        });
        let crossings: Vec<_> = ends.filter(|p| (p.x - 3.0).abs() < 0.01).collect();
        assert_eq!(crossings.len(), 2);
        for p in crossings {
            // Arcs made of cubics are off by up to 0.03%.
            assert!((p.y.abs() - 4.0).abs() < 2e-3, "{p:?}");
            assert!((p.x - 3.0).abs() < 1e-6, "{p:?}");
        }
        assert_eq!(lens.elements().len(), 6);
    }

    #[test]
    fn overlaps_disappear() {
        let mut builder = PathBuilder::new();
        builder.add_rect(Rect::from_ltrb(0.0, 0.0, 6.0, 6.0));
        builder.add_rect(Rect::from_ltrb(3.0, 3.0, 9.0, 9.0));
        let simple = builder.clone().finish(FillRule::NonZero).simplified();
        assert_eq!(points(&simple.unwrap()).len(), 8);
        // With this rule, the middle is a hole that touches the outside in two corners.
        let holes = builder.finish(FillRule::EvenOdd).simplified().unwrap();
        let contours = |e: &&PathElement| matches!(e, PathElement::MoveTo(_));
        assert_eq!(holes.elements().iter().filter(contours).count(), 2);
    }

    #[test]
    fn strange_paths_are_refused_or_empty() {
        let empty = PathBuilder::new().finish(FillRule::NonZero);
        assert!(empty.simplified().unwrap().is_empty());
        let bad = rect(0.0, 0.0, f32::MAX, 1.0);
        assert!(bad.simplified().is_ok());
        let mut builder = PathBuilder::new();
        builder
            .move_to(Point::new(0.0, 0.0))
            .line_to(Point::new(f32::NAN, 1.0));
        assert!(builder.finish(FillRule::NonZero).simplified().is_err());
        let line = rect(1.0, 1.0, 5.0, 1.0);
        assert!(line.simplified().unwrap().is_empty());
    }
}
