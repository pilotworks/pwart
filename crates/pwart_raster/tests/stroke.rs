//! Checks strokes against their definition and against another implementation.

use pwart_core::{
    Affine, Cap, FillRule, Join, Path, PathBuilder, PathElement, Point, RRect, Radius, Rect, Stroke,
};
use pwart_raster::{PixelRect, path_bounds, path_mask};
use pwart_testing::Random;

const SIZE: i32 = 60;
const REGION: PixelRect = PixelRect::new(0, 0, SIZE, SIZE);

fn build(f: impl FnOnce(&mut PathBuilder)) -> Path {
    let mut builder = PathBuilder::new();
    f(&mut builder);
    builder.finish(FillRule::NonZero)
}

fn p(x: f32, y: f32) -> Point {
    Point::new(x, y)
}

fn mask(path: &Path, stroke: &Stroke, transform: Affine) -> Vec<u8> {
    path_mask(path, Some(stroke), transform, REGION)
}

fn at(mask: &[u8], x: i32, y: i32) -> u8 {
    mask[(y * SIZE + x) as usize]
}

fn round(width: f32) -> Stroke {
    Stroke::new(width)
        .with_join(Join::Round)
        .with_cap(Cap::Round)
}

/// Many points along each contour, by plain evaluation of the curves.
fn center_line(path: &Path) -> Vec<Vec<[f64; 2]>> {
    let f = |p: Point| [f64::from(p.x), f64::from(p.y)];
    let mut contours: Vec<Vec<[f64; 2]>> = Vec::new();
    for element in path.elements() {
        let points = match *element {
            PathElement::MoveTo(p) => {
                contours.push(vec![f(p)]);
                continue;
            }
            PathElement::LineTo(p) => vec![f(p)],
            PathElement::QuadTo(p, q) => vec![f(p), f(q)],
            PathElement::CubicTo(p, q, r) => vec![f(p), f(q), f(r)],
            PathElement::Close => vec![contours.last().unwrap()[0]],
        };
        let contour = contours.last_mut().unwrap();
        let mut all = vec![*contour.last().unwrap()];
        all.extend(points);
        let steps = if all.len() == 2 { 1 } else { 400 };
        for i in 1..=steps {
            let t = f64::from(i) / f64::from(steps);
            let mut q = all.clone();
            while q.len() > 1 {
                q = q
                    .windows(2)
                    .map(|w| [0, 1].map(|k| w[0][k] + (w[1][k] - w[0][k]) * t))
                    .collect();
            }
            contour.push(q[0]);
        }
    }
    contours
}

fn distance_to(contours: &[Vec<[f64; 2]>], [x, y]: [f64; 2]) -> f64 {
    let mut nearest = f64::INFINITY;
    for w in contours.iter().flat_map(|c| c.windows(2)) {
        let ([ax, ay], [bx, by]) = (w[0], w[1]);
        let (dx, dy) = (bx - ax, by - ay);
        let squared = dx * dx + dy * dy;
        let t = if squared > 0.0 {
            (((x - ax) * dx + (y - ay) * dy) / squared).clamp(0.0, 1.0)
        } else {
            0.0
        };
        nearest = nearest.min((x - ax - t * dx).hypot(y - ay - t * dy));
    }
    nearest
}

/// A stroke with round joins and caps is everything within half its width of the
/// line. That is the definition, and it holds for every path, including cusps and
/// curves tighter than the pen. Distances are measured in local space, so this
/// also checks how transforms distort the pen.
///
/// Returns the largest and the mean error over all pixels.
fn error_of_round_stroke(path: &Path, width: f32, transform: Affine) -> (f64, f64) {
    const N: i32 = 12;
    let actual = mask(path, &round(width), transform);
    let contours = center_line(path);
    let [a, b, c, d, e, f] = [
        transform.a,
        transform.b,
        transform.c,
        transform.d,
        transform.e,
        transform.f,
    ]
    .map(f64::from);
    let det = a * d - b * c;
    let to_local = |x: f64, y: f64| {
        let (x, y) = (x - e, y - f);
        [(d * x - c * y) / det, (a * y - b * x) / det]
    };
    // Pixels are uniform unless the edge comes close.
    let pixel_size = (d.hypot(c) + a.hypot(b)) / det.abs();
    let radius = f64::from(width) / 2.0;
    let (mut largest, mut total) = (0.0_f64, 0.0);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let center = to_local(f64::from(x) + 0.5, f64::from(y) + 0.5);
            let distance = distance_to(&contours, center);
            let expected = if (distance - radius).abs() > pixel_size {
                f64::from(u8::from(distance < radius))
            } else {
                let mut hits = 0;
                for i in 0..N * N {
                    let offset = |v: i32| (f64::from(v) + 0.5) / f64::from(N);
                    let sample =
                        to_local(f64::from(x) + offset(i % N), f64::from(y) + offset(i / N));
                    hits += i32::from(distance_to(&contours, sample) <= radius);
                }
                f64::from(hits) / f64::from(N * N)
            };
            let difference = f64::from(at(&actual, x, y)) / 255.0 - expected;
            largest = largest.max(difference.abs());
            total += difference;
        }
    }
    (largest, total / f64::from(SIZE * SIZE))
}

#[test]
fn round_strokes_cover_everything_near_the_line() {
    let cases = [
        (
            "line",
            build(|b| {
                b.move_to(p(10.3, 12.0)).line_to(p(48.0, 41.5));
            }),
        ),
        (
            "corner",
            build(|b| {
                b.move_to(p(8.0, 50.0))
                    .line_to(p(30.0, 10.0))
                    .line_to(p(38.0, 50.0));
            }),
        ),
        (
            "back and forth",
            build(|b| {
                b.move_to(p(12.0, 30.0))
                    .line_to(p(45.0, 30.0))
                    .line_to(p(25.0, 30.0));
            }),
        ),
        (
            "closed",
            build(|b| {
                b.move_to(p(15.0, 45.0))
                    .line_to(p(30.0, 12.0))
                    .line_to(p(47.0, 45.0))
                    .close();
            }),
        ),
        (
            "curve",
            build(|b| {
                b.move_to(p(10.0, 45.0))
                    .quad_to(p(30.0, -5.0), p(50.0, 45.0));
            }),
        ),
        (
            // Stops at the top for a moment, and leaves in the opposite direction.
            "cusp",
            build(|b| {
                b.move_to(p(10.0, 45.0))
                    .cubic_to(p(50.0, 5.0), p(10.0, 5.0), p(50.0, 45.0));
            }),
        ),
        (
            "loop",
            build(|b| {
                b.move_to(p(15.0, 48.0))
                    .cubic_to(p(75.0, 0.0), p(-15.0, 0.0), p(45.0, 48.0));
            }),
        ),
        (
            // Runs to the right beyond its end, and back again.
            "flat curve that turns back",
            build(|b| {
                b.move_to(p(15.0, 30.0))
                    .quad_to(p(70.0, 30.0), p(20.0, 30.0));
            }),
        ),
        (
            "tighter than the pen",
            build(|b| {
                b.move_to(p(28.0, 15.0))
                    .cubic_to(p(30.0, 55.0), p(31.0, 55.0), p(33.0, 15.0));
            }),
        ),
    ];
    let stretched = Affine::translate(-30.0, -30.0)
        .then(Affine::scale(1.2, 0.5))
        .then(Affine::rotate(0.5))
        .then(Affine::translate(30.0, 30.0));
    for (name, path) in &cases {
        for width in [0.6, 3.0, 13.0] {
            for transform in [Affine::IDENTITY, stretched] {
                let (largest, mean) = error_of_round_stroke(path, width, transform);
                println!("{name} {width}: largest {largest:.3} mean {mean:.5}");
                // The samples themselves are off by up to 1 / 12 along an edge.
                assert!(largest < 0.09, "{name} {width}: largest {largest}");
                assert!(mean.abs() < 0.001, "{name} {width}: mean {mean}");
            }
        }
    }
}

#[test]
fn round_strokes_of_random_curves_are_right() {
    let mut random = Random::new(7);
    let mut worst = 0.0_f64;
    for round in 0..40 {
        let mut point = || p(random.range(10.0, 50.0), random.range(10.0, 50.0));
        let points = [0; 4].map(|_| point());
        let path = build(|b| {
            b.move_to(points[0])
                .cubic_to(points[1], points[2], points[3]);
        });
        // Few and coarse bits when small, compared to a wide pen.
        let shrink = random.range(0.1, 1.0);
        let transform = Affine::scale(shrink, shrink);
        let width = random.range(5.0, 30.0);
        let (largest, mean) = error_of_round_stroke(&path, width, transform);
        worst = worst.max(largest);
        assert!(
            largest < 0.09,
            "{round}: {largest} {points:?} {width} {shrink}"
        );
        assert!(mean.abs() < 0.001, "{round}: {mean}");
    }
    println!("random curves: largest {worst:.3}");
}

/// The pen reaches 20 to both sides while it goes around three quarters of a
/// circle with a radius of only 2, so it sweeps over the whole disk. The inner side
/// runs backwards all the time. After half a turn it meets the area of the outer
/// side, and the two must not cancel each other out.
#[test]
fn turns_much_tighter_than_the_pen_leave_no_holes() {
    let arc = build(|b| {
        let k = 2.0 * 0.552_284_8;
        b.move_to(p(28.0, 30.0))
            .cubic_to(p(28.0, 30.0 - k), p(30.0 - k, 28.0), p(30.0, 28.0))
            .cubic_to(p(30.0 + k, 28.0), p(32.0, 30.0 - k), p(32.0, 30.0))
            .cubic_to(p(32.0, 30.0 + k), p(30.0 + k, 32.0), p(30.0, 32.0));
    });
    let mask = mask(&arc, &Stroke::new(40.0), Affine::IDENTITY);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let distance = f64::from(x - 30).hypot(f64::from(y - 30));
            if distance < 16.0 {
                assert_eq!(at(&mask, x, y), 255, "({x}, {y})");
            }
        }
    }
}

#[test]
fn joins_have_the_right_shape() {
    // A right angle, pointing to the upper right.
    let corner = build(|b| {
        b.move_to(p(10.0, 20.0))
            .line_to(p(40.0, 20.0))
            .line_to(p(40.0, 50.0));
    });
    let area = |join| {
        let mask = mask(
            &corner,
            &Stroke::new(10.0).with_join(join),
            Affine::IDENTITY,
        );
        mask.iter().map(|v| f64::from(*v) / 255.0).sum::<f64>()
    };
    // Two arms of 30 x 10 overlap in a square of 5 x 5. The rest of the corner is
    // another such square, a quarter circle or half a square.
    let arms = 30.0 * 10.0 * 2.0 - 25.0;
    let expected = [
        (Join::Miter, arms + 25.0),
        (Join::Round, arms + 25.0 * std::f64::consts::FRAC_PI_4),
        (Join::Bevel, arms + 12.5),
    ];
    for (join, expected) in expected {
        assert!(
            (area(join) - expected).abs() < 0.1,
            "{join:?}: {}",
            area(join)
        );
    }
}

#[test]
fn sharp_miters_are_cut_off_at_the_limit() {
    // The two lines enclose 30 degrees: the point is 1 / sin(15) = 3.86 widths long.
    let (sin, cos) = 15_f32.to_radians().sin_cos();
    let corner = build(|b| {
        b.move_to(p(30.0 - 30.0 * sin, 20.0 + 30.0 * cos))
            .line_to(p(30.0, 20.0))
            .line_to(p(30.0 + 30.0 * sin, 20.0 + 30.0 * cos));
    });
    let top = |limit| {
        let stroke = Stroke::new(8.0).with_miter_limit(limit);
        let mask = mask(&corner, &stroke, Affine::IDENTITY);
        (0..SIZE).find(|y| at(&mask, 29, *y) > 0).unwrap()
    };
    // Half of 3.86 * 8 above the corner at 20.
    assert_eq!(top(3.9), 4);
    assert_eq!(top(3.8), 18);
}

#[test]
fn caps_have_the_right_length() {
    let line = build(|b| {
        b.move_to(p(20.0, 30.0)).line_to(p(40.0, 30.0));
    });
    let area = |cap| {
        let mask = mask(&line, &Stroke::new(8.0).with_cap(cap), Affine::IDENTITY);
        mask.iter().map(|v| f64::from(*v) / 255.0).sum::<f64>()
    };
    assert_eq!(area(Cap::Butt), 160.0);
    assert_eq!(area(Cap::Square), 160.0 + 64.0);
    // Circles are made of chords, so up to 1.7% of a pixel is missing all around.
    assert!((area(Cap::Round) - 160.0 - 16.0 * std::f64::consts::PI).abs() < 0.5);
}

/// The end of a curve must be cut at a right angle to the curve itself, not to
/// the last straight bit it is made of.
#[test]
fn butt_caps_are_perpendicular_to_the_curve() {
    let curve = build(|b| {
        b.move_to(p(30.0, 10.0))
            .quad_to(p(55.0, 10.0), p(55.0, 40.0));
    });
    let mask = mask(&curve, &Stroke::new(16.0), Affine::IDENTITY);
    // Starts to the right at x = 30, from y = 2 to 18.
    for y in 0..20 {
        assert_eq!(at(&mask, 29, y), 0, "{y}");
        assert_eq!(at(&mask, 30, y) > 250, (2..18).contains(&y), "{y}");
    }
    // Ends going down at y = 40, from x = 47 on.
    for x in 40..SIZE {
        assert_eq!(at(&mask, x, 40), 0, "{x}");
        assert_eq!(at(&mask, x, 39) > 250, x >= 47, "{x}");
    }
}

#[test]
fn closed_contours_have_a_join_instead_of_caps() {
    let square = |closed: bool| {
        build(|b| {
            b.move_to(p(20.0, 20.0))
                .line_to(p(40.0, 20.0))
                .line_to(p(40.0, 40.0));
            b.line_to(p(20.0, 40.0));
            if closed {
                b.close();
            } else {
                b.line_to(p(20.0, 20.0));
            }
        })
    };
    let corner = |closed| {
        at(
            &mask(&square(closed), &Stroke::new(6.0), Affine::IDENTITY),
            17,
            17,
        )
    };
    assert_eq!(corner(true), 255);
    assert_eq!(corner(false), 0);
}

#[test]
fn contours_without_length_are_dots() {
    let dot = build(|b| {
        b.move_to(p(30.0, 30.0)).line_to(p(30.0, 30.0));
    });
    let area = |cap| {
        let mask = mask(&dot, &Stroke::new(10.0).with_cap(cap), Affine::IDENTITY);
        mask.iter().map(|v| f64::from(*v) / 255.0).sum::<f64>()
    };
    assert_eq!(area(Cap::Butt), 0.0);
    assert_eq!(area(Cap::Square), 100.0);
    assert!((area(Cap::Round) - 25.0 * std::f64::consts::PI).abs() < 0.6);
}

/// Which pixels along a horizontal line are covered.
fn dashes(path: &Path, stroke: &Stroke, y: i32) -> Vec<(i32, i32)> {
    let mask = mask(path, stroke, Affine::IDENTITY);
    let mut runs: Vec<(i32, i32)> = Vec::new();
    for x in (0..SIZE).filter(|x| at(&mask, *x, y) == 255) {
        match runs.last_mut() {
            Some((_, end)) if *end == x => *end += 1,
            _ => runs.push((x, x + 1)),
        }
    }
    runs
}

#[test]
fn dashes_follow_the_pattern() {
    let line = build(|b| {
        b.move_to(p(5.0, 30.0)).line_to(p(45.0, 30.0));
    });
    let stroke = |lengths: &[f32], offset| {
        // The canvas repeats odd patterns. Here they have to be even.
        Stroke::new(4.0).with_dash(lengths, offset)
    };
    assert_eq!(
        dashes(&line, &stroke(&[10.0, 5.0], 0.0), 30),
        [(5, 15), (20, 30), (35, 45)]
    );
    assert_eq!(
        dashes(&line, &stroke(&[10.0, 5.0], 7.0), 30),
        [(5, 8), (13, 23), (28, 38), (43, 45)]
    );
    assert_eq!(
        dashes(&line, &stroke(&[10.0, 5.0], -3.0), 30),
        [(8, 18), (23, 33), (38, 45)]
    );
    assert_eq!(dashes(&line, &stroke(&[100.0, 5.0], 0.0), 30), [(5, 45)]);
    assert_eq!(dashes(&line, &stroke(&[5.0, 100.0], 5.0), 30), []);
    // Dashes of length zero are dots, if the cap allows it.
    let dots = stroke(&[0.0, 10.0], 0.0).with_cap(Cap::Square);
    assert_eq!(
        dashes(&line, &dots, 30),
        [(3, 7), (13, 17), (23, 27), (33, 37)]
    );
}

#[test]
fn dashes_go_around_corners_and_across_the_start() {
    let square = build(|b| {
        b.add_rect(Rect::from_ltrb(10.0, 10.0, 50.0, 50.0));
    });
    // The contour is 160 long. Dashes of 30 begin at 150, 30 before each side is
    // half done, and so on: all four corners lie inside a dash.
    let stroke = Stroke::new(6.0).with_dash(&[20.0, 20.0], 10.0);
    let mask = mask(&square, &stroke, Affine::IDENTITY);
    for (x, y) in [(7, 7), (52, 7), (52, 52), (7, 52)] {
        assert_eq!(at(&mask, x, y), 255, "corner at ({x}, {y})");
    }
    for (x, y) in [(30, 10), (50, 30), (30, 50), (10, 30)] {
        assert_eq!(at(&mask, x, y), 0, "gap at ({x}, {y})");
    }
}

#[test]
fn absurd_dash_patterns_are_drawn_solid() {
    let line = build(|b| {
        b.move_to(p(-1e6, 30.0)).line_to(p(1e6, 30.0));
    });
    let stroke = Stroke::new(4.0).with_dash(&[1e-4, 1e-4], 0.0);
    assert_eq!(dashes(&line, &stroke, 30), [(0, 60)]);
}

/// Random polylines with every join, cap and some dashes. `tiny-skia` traces
/// outlines, so the two have nothing in common.
#[test]
fn strokes_match_tiny_skia() {
    let mut random = Random::new(5);
    let (mut worst, mut worst_mean) = (0, 0.0_f64);
    for round in 0..200 {
        let count = 2 + random.next_u64() % 4;
        let points: Vec<[f32; 2]> = (0..count)
            .map(|_| [random.range(8.0, 52.0), random.range(8.0, 52.0)])
            .collect();
        let is_closed = count > 2 && random.one_in(3);
        let pick = (random.next_u64() % 9) as usize;
        let (join, their_join) = [
            (Join::Miter, tiny_skia::LineJoin::Miter),
            (Join::Round, tiny_skia::LineJoin::Round),
            (Join::Bevel, tiny_skia::LineJoin::Bevel),
        ][pick % 3];
        let (cap, their_cap) = [
            (Cap::Butt, tiny_skia::LineCap::Butt),
            (Cap::Round, tiny_skia::LineCap::Round),
            (Cap::Square, tiny_skia::LineCap::Square),
        ][pick / 3];
        let width = random.range(1.0, 9.0);
        let pattern = [random.range(3.0, 20.0), random.range(3.0, 20.0)];
        let is_dashed = random.one_in(3);

        let path = build(|b| {
            for [x, y] in &points {
                b.line_to(p(*x, *y));
            }
            if is_closed {
                b.close();
            }
        });
        let mut stroke = Stroke::new(width).with_join(join).with_cap(cap);
        if is_dashed {
            stroke = stroke.with_dash(&pattern, 4.0);
        }
        let ours = mask(&path, &stroke, Affine::IDENTITY);

        let mut builder = tiny_skia::PathBuilder::new();
        builder.move_to(points[0][0], points[0][1]);
        for [x, y] in &points[1..] {
            builder.line_to(*x, *y);
        }
        if is_closed {
            builder.close();
        }
        let their_stroke = tiny_skia::Stroke {
            width,
            miter_limit: 4.0,
            line_cap: their_cap,
            line_join: their_join,
            dash: is_dashed
                .then(|| tiny_skia::StrokeDash::new(pattern.to_vec(), 4.0))
                .flatten(),
        };
        let mut pixmap = tiny_skia::Pixmap::new(SIZE as u32, SIZE as u32).unwrap();
        pixmap.stroke_path(
            &builder.finish().unwrap(),
            &tiny_skia::Paint::default(),
            &their_stroke,
            tiny_skia::Transform::identity(),
            None,
        );
        let mut total = 0.0;
        for (our, their) in ours.iter().zip(pixmap.pixels()) {
            worst = worst.max(our.abs_diff(their.alpha()));
            total += f64::from(*our) - f64::from(their.alpha());
            // It only has 4 rows and 16 columns of samples per pixel.
            assert!(
                our.abs_diff(their.alpha()) <= 70,
                "round {round}: {our} != {}, {stroke:?} {points:?}",
                their.alpha()
            );
        }
        worst_mean = worst_mean.max((total / ours.len() as f64).abs());
    }
    println!("tiny-skia: largest {worst} mean {worst_mean:.3}");
    assert!(worst_mean < 1.0, "{worst_mean}");
}

#[test]
fn nothing_is_drawn_outside_the_bounds() {
    let mut random = Random::new(6);
    for _ in 0..200 {
        let mut point = || p(random.range(15.0, 45.0), random.range(15.0, 45.0));
        let points = [0; 5].map(|_| point());
        let path = build(|b| {
            b.move_to(points[0])
                .line_to(points[1])
                .cubic_to(points[2], points[3], points[4]);
        });
        let transform = Affine::translate(-30.0, -30.0)
            .then(Affine::scale(
                random.range(0.3, 1.0),
                random.range(0.3, 1.0),
            ))
            .then(Affine::rotate(random.range(0.0, 6.0)))
            .then(Affine::translate(30.0, 30.0));
        for join in [Join::Miter, Join::Round] {
            let stroke = Stroke::new(5.0).with_join(join).with_cap(Cap::Square);
            let bounds = path_bounds(&path, Some(&stroke), transform);
            let mask = mask(&path, &stroke, transform);
            for (i, value) in mask.iter().enumerate() {
                let (x, y) = (i as i32 % SIZE, i as i32 / SIZE);
                let is_inside = (bounds.left..bounds.right).contains(&x)
                    && (bounds.top..bounds.bottom).contains(&y);
                assert!(is_inside || *value == 0, "({x}, {y}) outside of {bounds:?}");
            }
        }
    }
}

/// The canvas draws simple boxes as rings. Both ways must look the same.
#[test]
fn rings_match_real_strokes() {
    use pwart_core::{Canvas, Color, Paint};
    let rect = Rect::from_ltrb(12.3, 15.6, 47.1, 44.0);
    let radii = [0.0, 3.0, 9.0, 12.0].map(Radius::circular);
    for shape in [RRect::uniform(rect, 0.0), RRect::new(rect, radii)] {
        for width in [1.0, 5.0, 12.0] {
            let stroke = Stroke::new(width);
            let mut canvas = Canvas::new();
            canvas.draw_rrect(
                &shape,
                &Paint::solid(Color::BLACK).with_stroke(stroke.clone()),
            );
            let ring = pwart_raster::render(&canvas.finish(), 60, 60, None);
            let real = mask(&Path::from_rrect(&shape), &stroke, Affine::IDENTITY);
            for (a, b) in ring.pixels().iter().zip(&real) {
                // Rounded corners are estimated in one and nearly exact in the other.
                assert!(a[3].abs_diff(*b) <= 20, "{shape:?} {width}: {} {b}", a[3]);
            }
        }
    }
}

#[test]
fn a_stroke_that_fills_makes_the_shape_larger() {
    let square = |clockwise: bool| {
        build(|b| {
            let mut corners = [p(20.0, 20.0), p(40.0, 20.0), p(40.0, 40.0), p(20.0, 40.0)];
            if !clockwise {
                corners.reverse();
            }
            b.move_to(corners[0]);
            corners[1..].iter().for_each(|corner| {
                b.line_to(*corner);
            });
            b.close();
        })
    };
    let larger = build(|b| {
        b.add_rect(Rect::from_ltrb(17.5, 17.5, 42.5, 42.5));
    });
    let expected = path_mask(&larger, None, Affine::IDENTITY, REGION);
    // Strokes always wind the same way. The inside must not cancel them out.
    for clockwise in [true, false] {
        let stroke = Stroke::new(5.0).with_fill();
        assert_eq!(
            mask(&square(clockwise), &stroke, Affine::IDENTITY),
            expected
        );
    }
}

#[test]
fn a_stroke_that_fills_covers_both_and_nothing_else() {
    let mut random = Random::new(7);
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        for _ in 0..60 {
            let mut builder = PathBuilder::new();
            for _ in 0..2 {
                let mut point = || p(random.range(5.0, 55.0), random.range(5.0, 55.0));
                builder.move_to(point());
                builder.line_to(point()).quad_to(point(), point());
                builder.line_to(point()).close();
            }
            let path = builder.finish(rule);
            let stroke = round(random.range(0.2, 6.0));
            let inside = path_mask(&path, None, Affine::IDENTITY, REGION);
            let line = mask(&path, &stroke, Affine::IDENTITY);
            let both = mask(&path, &stroke.with_fill(), Affine::IDENTITY);
            for ((inside, line), both) in inside.into_iter().zip(line).zip(both) {
                // Rounding, and curves that are cut into straight lines elsewhere.
                assert!(both.saturating_add(2) >= inside.max(line));
                assert!(both <= inside.saturating_add(line).saturating_add(2));
            }
        }
    }
}
