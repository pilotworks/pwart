use pwart_core::{Affine, Path, PathElement, Point};

/// How far a line may stray from the curve it replaces, in device pixels. Lines
/// cut every bend a little short, so this also limits how much shapes shrink.
pub const TOLERANCE: f64 = 0.025;

/// Keeps absurdly large curves from using up all memory. Reached by curves that
/// bulge out by about half a million pixels.
const MAX_SEGMENTS: f64 = 4096.0;

type Vec2 = [f64; 2];

/// Calls `line` for every line segment of the transformed path, closing open
/// contours.
///
/// Transforms the control points first, because the tolerance is in pixels.
pub fn flatten(path: &Path, transform: Affine, line: impl FnMut(Vec2, Vec2)) {
    flatten_until(path, transform, line, || false);
}

/// Like `flatten`, but gives up once `is_done` returns true.
pub(crate) fn flatten_until(
    path: &Path,
    transform: Affine,
    mut line: impl FnMut(Vec2, Vec2),
    is_done: impl Fn() -> bool,
) {
    let map = |p: Point| {
        let Affine { a, b, c, d, e, f } = transform;
        let [a, b, c, d, e, f, x, y] = [a, b, c, d, e, f, p.x, p.y].map(f64::from);
        [a * x + c * y + e, b * x + d * y + f]
    };
    let mut start = [0.0; 2];
    let mut current = start;
    for element in path.elements() {
        if is_done() {
            return;
        }
        match *element {
            PathElement::MoveTo(p) => {
                line(current, start);
                start = map(p);
                current = start;
            }
            PathElement::LineTo(p) => {
                let end = map(p);
                line(current, end);
                current = end;
            }
            PathElement::QuadTo(p1, p2) => {
                let (p0, p1, p2) = (current, map(p1), map(p2));
                // The error of `n` equal steps is `bend / (4 * n * n)`.
                let steps = step_count(bend(p0, p1, p2) / 4.0);
                for i in 1..=steps {
                    let t = f64::from(i) / f64::from(steps);
                    let next = lerp(lerp(p0, p1, t), lerp(p1, p2, t), t);
                    line(current, next);
                    current = next;
                }
            }
            PathElement::CubicTo(p1, p2, p3) => {
                let (p0, p1, p2, p3) = (current, map(p1), map(p2), map(p3));
                let steps = cubic_steps(p0, p1, p2, p3);
                for i in 1..=steps {
                    let t = f64::from(i) / f64::from(steps);
                    let (a, b, c) = (lerp(p0, p1, t), lerp(p1, p2, t), lerp(p2, p3, t));
                    let next = lerp(lerp(a, b, t), lerp(b, c, t), t);
                    line(current, next);
                    current = next;
                }
            }
            PathElement::Close => {
                line(current, start);
                current = start;
            }
        }
    }
    line(current, start);
}

/// Number of equal steps after which a transformed cubic is flat enough. The
/// control points are in local space.
pub(crate) fn curve_steps(curve: [Vec2; 4], transform: Affine) -> u32 {
    let Affine { a, b, c, d, .. } = transform;
    let [a, b, c, d] = [a, b, c, d].map(f64::from);
    // Moving does not change how much a curve bends.
    let [p0, p1, p2, p3] = curve.map(|[x, y]| [a * x + c * y, b * x + d * y]);
    cubic_steps(p0, p1, p2, p3)
}

/// The error of `n` steps is at most `6 * bend / (8 * n * n)`, by the larger of
/// both bends.
fn cubic_steps(p0: Vec2, p1: Vec2, p2: Vec2, p3: Vec2) -> u32 {
    step_count(bend(p0, p1, p2).max(bend(p1, p2, p3)) * 0.75)
}

/// Steps needed when a single one would be off by `error`.
fn step_count(error: f64) -> u32 {
    (error / TOLERANCE).sqrt().ceil().clamp(1.0, MAX_SEGMENTS) as u32
}

/// Length of the second difference: zero when the points are evenly spaced on a
/// line.
fn bend(a: Vec2, b: Vec2, c: Vec2) -> f64 {
    (a[0] - 2.0 * b[0] + c[0]).hypot(a[1] - 2.0 * b[1] + c[1])
}

/// Exact at `t == 1`, so curves end where the next segment begins.
fn lerp(a: Vec2, b: Vec2, t: f64) -> Vec2 {
    [0, 1].map(|i| a[i] * (1.0 - t) + b[i] * t)
}

#[cfg(test)]
mod tests {
    use pwart_core::{FillRule, PathBuilder};
    use pwart_testing::Random;

    use super::*;

    fn distance(p: Vec2, a: Vec2, b: Vec2) -> f64 {
        let ab = [b[0] - a[0], b[1] - a[1]];
        let ap = [p[0] - a[0], p[1] - a[1]];
        let squared = ab[0] * ab[0] + ab[1] * ab[1];
        let t = if squared > 0.0 {
            ((ap[0] * ab[0] + ap[1] * ab[1]) / squared).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (ap[0] - t * ab[0]).hypot(ap[1] - t * ab[1])
    }

    #[test]
    fn lines_stay_within_the_tolerance() {
        let mut random = Random::new(1);
        for _ in 0..200 {
            let mut point = || Point::new(random.range(0.0, 300.0), random.range(0.0, 300.0));
            let [p0, p1, p2, p3] = [point(), point(), point(), point()];
            let quad = |t: f64| {
                let [a, b, c] = [p0, p1, p2].map(|p| [f64::from(p.x), f64::from(p.y)]);
                [0, 1].map(|i| a[i] * (1.0 - t).powi(2) + 2.0 * b[i] * t * (1.0 - t) + c[i] * t * t)
            };
            let cubic = |t: f64| {
                let [a, b, c, d] = [p0, p1, p2, p3].map(|p| [f64::from(p.x), f64::from(p.y)]);
                let s = 1.0 - t;
                [0, 1].map(|i| {
                    a[i] * s.powi(3)
                        + 3.0 * b[i] * t * s * s
                        + 3.0 * c[i] * t * t * s
                        + d[i] * t.powi(3)
                })
            };
            let check = |builder: PathBuilder, curve: &dyn Fn(f64) -> Vec2| {
                let mut lines = Vec::new();
                let path = builder.finish(FillRule::NonZero);
                flatten(&path, Affine::IDENTITY, |a, b| lines.push((a, b)));
                for i in 0..=300 {
                    let p = curve(f64::from(i) / 300.0);
                    let nearest = lines
                        .iter()
                        .map(|(a, b)| distance(p, *a, *b))
                        .fold(f64::INFINITY, f64::min);
                    assert!(nearest <= TOLERANCE * 1.0001, "{nearest}");
                }
            };
            let mut builder = PathBuilder::new();
            builder.move_to(p0).quad_to(p1, p2);
            check(builder, &quad);
            let mut builder = PathBuilder::new();
            builder.move_to(p0).cubic_to(p1, p2, p3);
            check(builder, &cubic);
        }
    }

    #[test]
    fn contours_are_closed_and_connected() {
        let p = Point::new;
        let mut builder = PathBuilder::new();
        builder
            .move_to(p(1.0, 1.0))
            .quad_to(p(9.0, 1.0), p(9.0, 9.0))
            .move_to(p(20.0, 20.0))
            .line_to(p(30.0, 20.0))
            .line_to(p(30.0, 30.0))
            .close();
        // In a closed contour every point is entered as often as it is left.
        let mut sum = [0.0; 2];
        let mut previous: Option<Vec2> = None;
        flatten(
            &builder.finish(FillRule::NonZero),
            Affine::rotate(0.3),
            |a, b| {
                if a != b {
                    sum = [sum[0] + b[0] - a[0], sum[1] + b[1] - a[1]];
                    previous = Some(b);
                }
            },
        );
        assert!(previous.is_some() && sum[0].abs() < 1e-9 && sum[1].abs() < 1e-9);
    }
}
