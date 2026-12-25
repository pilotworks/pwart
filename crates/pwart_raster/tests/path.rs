//! Checks path masks against answers that share no code with the rasterizer.

use pwart_core::{Affine, FillRule, Path, PathBuilder, PathElement, Point, RRect, Rect};
use pwart_raster::{PixelRect, path_bounds, path_mask};
use pwart_testing::{Random, random_path};

const SIZE: i32 = 40;
const REGION: PixelRect = PixelRect::new(0, 0, SIZE, SIZE);

fn build(rule: FillRule, f: impl FnOnce(&mut PathBuilder)) -> Path {
    let mut builder = PathBuilder::new();
    f(&mut builder);
    builder.finish(rule)
}

fn at(mask: &[u8], x: i32, y: i32) -> u8 {
    mask[(y * SIZE + x) as usize]
}

/// A five-pointed star drawn in one stroke, around (20, 20).
fn star(rule: FillRule) -> Path {
    build(rule, |b| {
        for i in 0..5_u8 {
            let angle = f32::from(i) * 0.8 * std::f32::consts::PI;
            let p = Point::new(20.0 + 18.0 * angle.sin(), 20.0 - 18.0 * angle.cos());
            if i == 0 {
                b.move_to(p);
            } else {
                b.line_to(p);
            }
        }
        b.close();
    })
}

/// Contours as fine polygons, by plain evaluation of the curves.
fn polygons(path: &Path) -> Vec<Vec<[f64; 2]>> {
    let f = |p: Point| [f64::from(p.x), f64::from(p.y)];
    let mut contours: Vec<Vec<[f64; 2]>> = Vec::new();
    for element in path.elements() {
        if let PathElement::MoveTo(p) = element {
            contours.push(vec![f(*p)]);
            continue;
        }
        let contour = contours.last_mut().unwrap();
        let start = *contour.last().unwrap();
        let points = match *element {
            PathElement::LineTo(p) => vec![start, f(p)],
            PathElement::QuadTo(p, q) => vec![start, f(p), f(q)],
            PathElement::CubicTo(p, q, r) => vec![start, f(p), f(q), f(r)],
            PathElement::MoveTo(_) | PathElement::Close => continue,
        };
        for i in 1..=200 {
            let t = f64::from(i) / 200.0;
            // De Casteljau, for any number of points.
            let mut p = points.clone();
            while p.len() > 1 {
                p = p
                    .windows(2)
                    .map(|w| [0, 1].map(|k| w[0][k] + (w[1][k] - w[0][k]) * t))
                    .collect();
            }
            contour.push(p[0]);
        }
    }
    contours
}

/// Coverage of a whole row of pixels by testing 24 x 24 points in each.
fn sampled_row(contours: &[Vec<[f64; 2]>], rule: FillRule, y: i32) -> Vec<f64> {
    const N: i32 = 24;
    let mut hits = vec![0; SIZE as usize];
    for j in 0..N {
        let y = f64::from(y) + (f64::from(j) + 0.5) / f64::from(N);
        // Where a horizontal line meets the path, and in which direction.
        let mut crossings = Vec::new();
        for contour in contours {
            for i in 0..contour.len() {
                let (a, b) = (contour[i], contour[(i + 1) % contour.len()]);
                if (a[1] <= y) != (b[1] <= y) {
                    let x = a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
                    crossings.push((x, if a[1] < b[1] { 1 } else { -1 }));
                }
            }
        }
        for i in 0..SIZE * N {
            let x = (f64::from(i) + 0.5) / f64::from(N);
            let left = crossings.iter().filter(|(cx, _)| *cx < x);
            let winding: i32 = left.map(|(_, direction)| direction).sum();
            let is_inside = match rule {
                FillRule::NonZero => winding != 0,
                FillRule::EvenOdd => winding % 2 != 0,
            };
            hits[(i / N) as usize] += i32::from(is_inside);
        }
    }
    hits.iter()
        .map(|h| f64::from(*h) / f64::from(N * N))
        .collect()
}

/// Largest and mean error over all pixels.
fn error(path: &Path) -> (f64, f64) {
    let mask = path_mask(path, None, Affine::IDENTITY, REGION);
    let contours = polygons(path);
    let (mut largest, mut total) = (0.0_f64, 0.0);
    for y in 0..SIZE {
        for (x, expected) in sampled_row(&contours, path.fill_rule(), y)
            .iter()
            .enumerate()
        {
            let difference = f64::from(at(&mask, x as i32, y)) / 255.0 - expected;
            largest = largest.max(difference.abs());
            total += difference;
        }
    }
    (largest, total / f64::from(SIZE * SIZE))
}

#[test]
fn self_intersecting_star_follows_the_fill_rule() {
    let filled = path_mask(&star(FillRule::NonZero), None, Affine::IDENTITY, REGION);
    let hollow = path_mask(&star(FillRule::EvenOdd), None, Affine::IDENTITY, REGION);
    assert_eq!(at(&filled, 20, 20), 255);
    assert_eq!(at(&hollow, 20, 20), 0);
    // The points are inside either way.
    for mask in [&filled, &hollow] {
        assert_eq!(at(mask, 19, 8), 255);
        assert_eq!(at(mask, 2, 2), 0);
    }
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        let (largest, mean) = error(&star(rule));
        assert!(largest < 0.03 && mean.abs() < 0.001, "{largest} {mean}");
    }
}

/// The sampling itself is off by up to a few percent in single pixels.
#[test]
fn random_paths_match_supersampling() {
    let (mut worst, mut worst_mean) = (0.0_f64, 0.0_f64);
    for seed in 0..60 {
        let (largest, mean) = error(&random_path(seed, 40.0, 40.0));
        assert!(largest < 0.04, "seed {seed}: largest {largest}");
        assert!(mean.abs() < 0.001, "seed {seed}: mean {mean}");
        worst = worst.max(largest);
        worst_mean = worst_mean.max(mean.abs());
    }
    println!("random paths: largest {worst:.4} mean {worst_mean:.5}");
}

#[test]
fn overlapping_contours_do_not_add_up() {
    // Two half-covered copies of the same edge must stay half covered.
    let rect = Rect::from_ltrb(4.5, 4.0, 20.0, 20.0);
    let twice = build(FillRule::NonZero, |b| {
        b.add_rect(rect).add_rect(rect);
    });
    let mask = path_mask(&twice, None, Affine::IDENTITY, REGION);
    assert_eq!(at(&mask, 4, 10), 128);
    assert_eq!(at(&mask, 10, 10), 255);
    let twice = build(FillRule::EvenOdd, |b| {
        b.add_rect(rect).add_rect(rect);
    });
    let mask = path_mask(&twice, None, Affine::IDENTITY, REGION);
    assert!(mask.iter().all(|v| *v == 0));
}

#[test]
fn total_coverage_of_a_polygon_is_its_area() {
    let mut random = Random::new(4);
    for _ in 0..200 {
        let [a, b, c] =
            [0; 3].map(|_| Point::new(random.range(1.0, 39.0), random.range(1.0, 39.0)));
        let path = build(FillRule::NonZero, |p| {
            p.move_to(a).line_to(b).line_to(c);
        });
        let mask = path_mask(&path, None, Affine::IDENTITY, REGION);
        let total: f64 = mask.iter().map(|v| f64::from(*v) / 255.0).sum();
        let area = f64::from((b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y)).abs() / 2.0;
        // Every pixel on an edge is rounded to 1 / 255.
        assert!((total - area).abs() < 0.12, "{total} != {area}");
    }
}

#[test]
fn direction_does_not_matter() {
    for seed in 0..50 {
        let mut random = Random::new(seed);
        let points = [0; 7].map(|_| Point::new(random.range(0.0, 40.0), random.range(0.0, 40.0)));
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let polygon = |points: &[Point]| {
                let path = build(rule, |b| {
                    points.iter().for_each(|p| {
                        b.line_to(*p);
                    });
                });
                path_mask(&path, None, Affine::IDENTITY, REGION)
            };
            let mut reversed = points;
            reversed.reverse();
            let (a, b) = (polygon(&points), polygon(&reversed));
            // Rounding of areas that are exactly halfway may go either way.
            assert!(
                a.iter().zip(&b).all(|(a, b)| a.abs_diff(*b) <= 1),
                "seed {seed}"
            );
        }
    }
}

#[test]
fn a_region_is_a_window_into_the_full_mask() {
    for seed in 0..100 {
        let path = random_path(seed, 40.0, 40.0);
        let full = path_mask(&path, None, Affine::IDENTITY, REGION);
        // Moving by whole pixels and cutting out a part must not change values.
        let window = PixelRect::new(107, 211, 125, 230);
        let moved = Affine::translate(100.0, 200.0);
        let part = path_mask(&path, None, moved, window);
        for (i, value) in part.iter().enumerate() {
            let (x, y) = (7 + i as i32 % 18, 11 + i as i32 / 18);
            assert!(
                at(&full, x, y).abs_diff(*value) <= 1,
                "seed {seed} at ({x}, {y})"
            );
        }
    }
}

#[test]
fn nothing_is_covered_outside_the_bounds() {
    for seed in 0..100 {
        let path = random_path(seed, 30.0, 30.0);
        let transform = Affine::rotate(0.4).then(Affine::translate(10.3, 2.6));
        let bounds = path_bounds(&path, None, transform);
        let mask = path_mask(&path, None, transform, REGION);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let is_inside = (bounds.left..bounds.right).contains(&x)
                    && (bounds.top..bounds.bottom).contains(&y);
                assert!(
                    is_inside || at(&mask, x, y) == 0,
                    "seed {seed} at ({x}, {y})"
                );
            }
        }
    }
}

#[test]
fn rounded_rect_paths_match_the_shape() {
    let shape = RRect::uniform(Rect::from_ltrb(3.2, 4.7, 36.1, 30.0), 11.0);
    let mask = path_mask(&Path::from_rrect(&shape), None, Affine::IDENTITY, REGION);
    let mut canvas = pwart_core::Canvas::new(Rect::from_ltrb(0.0, 0.0, 40.0, 40.0));
    canvas.draw_rrect(&shape, &pwart_core::Paint::fill(pwart_core::Color::BLACK));
    let drawn = pwart_raster::render(&canvas.finish(), 40, 40, None);
    for (path, shape) in mask.iter().zip(drawn.pixels()) {
        // The shape formula is an estimate, the path is nearly exact.
        assert!(path.abs_diff(shape[3]) <= 14, "{path} != {}", shape[3]);
    }
}

#[test]
fn lines_without_area_draw_nothing() {
    let path = build(FillRule::NonZero, |b| {
        b.move_to(Point::new(5.0, 5.0))
            .line_to(Point::new(30.0, 25.0));
        b.move_to(Point::new(5.0, 9.0))
            .line_to(Point::new(30.0, 9.0));
    });
    let mask = path_mask(&path, None, Affine::IDENTITY, REGION);
    assert!(mask.iter().all(|v| *v == 0));
}
