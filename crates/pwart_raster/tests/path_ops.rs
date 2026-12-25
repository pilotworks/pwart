//! Checks combined paths point by point against their definition.

use pwart_core::{Affine, FillRule, Path, PathBuilder, PathElement, PathOp, RRect, Rect};
use pwart_raster::flatten;
use pwart_testing::{Random, random_path};

const OPS: [PathOp; 4] = [
    PathOp::Union,
    PathOp::Intersect,
    PathOp::Difference,
    PathOp::Xor,
];

/// Whether a point is inside, and how far it is from the nearest edge.
fn locate(path: &Path, x: f64, y: f64) -> (bool, f64) {
    let (mut winding, mut distance) = (0, f64::INFINITY);
    flatten(path, Affine::IDENTITY, |a, b| {
        if (a[1] <= y) != (b[1] <= y) {
            let t = (y - a[1]) / (b[1] - a[1]);
            if a[0] + (b[0] - a[0]) * t < x {
                winding += if b[1] > a[1] { 1 } else { -1 };
            }
        }
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = dx * dx + dy * dy;
        let t = ((x - a[0]) * dx + (y - a[1]) * dy) / length.max(1e-30);
        let t = t.clamp(0.0, 1.0);
        distance = distance.min((a[0] + dx * t - x).hypot(a[1] + dy * t - y));
    });
    let is_inside = match path.fill_rule() {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    };
    (is_inside, distance)
}

fn check(name: &str, a: &Path, b: &Path) {
    let mut random = Random::new(1);
    let results = OPS.map(|op| a.combine(b, op).unwrap());
    let mut checked = 0;
    for _ in 0..400 {
        let x = f64::from(random.range(-10.0, 110.0));
        let y = f64::from(random.range(-10.0, 110.0));
        let ((in_a, near_a), (in_b, near_b)) = (locate(a, x, y), locate(b, x, y));
        // `flatten` itself is off by 0.025.
        if near_a.min(near_b) < 0.1 {
            continue;
        }
        checked += 1;
        for (op, result) in OPS.iter().zip(&results) {
            let expected = match op {
                PathOp::Union => in_a || in_b,
                PathOp::Intersect => in_a && in_b,
                PathOp::Difference => in_a && !in_b,
                PathOp::Xor => in_a != in_b,
            };
            let (actual, _) = locate(result, x, y);
            assert_eq!(actual, expected, "{name}: {op:?} at {x}, {y}");
        }
    }
    assert!(checked > 100, "{name}");
}

#[test]
fn combined_areas_match_their_definition() {
    for seed in 0..150 {
        let a = random_path(seed, 100.0, 100.0);
        let b = random_path(seed + 10_000, 100.0, 100.0);
        check(&format!("seed {seed}"), &a, &b);
    }
}

/// Results must be as good as any other path. They have many shared points and edges.
#[test]
fn results_can_be_combined_again() {
    for seed in 0..60 {
        let [a, b, c] = [0, 1, 2].map(|i| random_path(seed + 1000 * i, 100.0, 100.0));
        let first = a.combine(&b, PathOp::Xor).unwrap();
        check(&format!("seed {seed}"), &first, &c);
        check(&format!("seed {seed}, again"), &first, &a);
    }
}

/// The outline of a union must not have any piece in its inside.
#[test]
fn results_do_not_overlap_themselves() {
    for seed in 0..60 {
        let simple = random_path(seed, 100.0, 100.0).simplified().unwrap();
        let mut random = Random::new(seed);
        for _ in 0..200 {
            let x = f64::from(random.range(0.0, 100.0));
            let y = f64::from(random.range(0.0, 100.0));
            let mut winding = 0;
            flatten(&simple, Affine::IDENTITY, |a, b| {
                if (a[1] <= y) != (b[1] <= y) {
                    let t = (y - a[1]) / (b[1] - a[1]);
                    if a[0] + (b[0] - a[0]) * t < x {
                        winding += if b[1] > a[1] { 1 } else { -1 };
                    }
                }
            });
            if locate(&simple, x, y).1 > 0.1 {
                assert!((-1..=0).contains(&winding), "seed {seed}: {winding}");
            }
        }
    }
}

/// With lines instead of curves, there would be many more pieces.
#[test]
fn curves_stay_curves() {
    let (mut pieces, mut lines) = (0, 0);
    for seed in 0..40 {
        let a = random_path(seed, 100.0, 100.0);
        let b = random_path(seed + 500, 100.0, 100.0);
        let result = a.combine(&b, PathOp::Union).unwrap();
        pieces += result.elements().len();
        flatten(&result, Affine::IDENTITY, |_, _| lines += 1);
    }
    assert!(3 * pieces < lines, "{pieces} pieces, {lines} lines");
}

/// Speed, roughly: the comparisons must not grow with the square of the size.
#[test]
fn many_shapes_are_combined_quickly() {
    let mut builder = PathBuilder::new();
    for i in 0..2500_u16 {
        let (x, y) = (f32::from(i % 50) * 7.0, f32::from(i / 50) * 7.0);
        let rect = Rect::from_xywh(x, y, 9.0, 9.0);
        builder.add_rrect(&RRect::uniform(rect, 4.0));
    }
    let shapes = builder.finish(FillRule::NonZero);
    let started = std::time::Instant::now();
    let whole = shapes.simplified().unwrap();
    println!("{:?}", started.elapsed());
    let contours = |e: &&PathElement| matches!(e, PathElement::MoveTo(_));
    // The outline, and a hole between every four.
    assert_eq!(
        whole.elements().iter().filter(contours).count(),
        1 + 49 * 49
    );
}
