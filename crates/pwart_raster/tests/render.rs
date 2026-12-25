use pwart_core::{Affine, BlendMode, Canvas, Color, Paint, Picture, Pixmap, Point, Rect};
use pwart_testing::Random;

const BLACK: Paint = Paint::fill(Color::BLACK);

fn record(f: impl FnOnce(&mut Canvas)) -> Picture {
    let mut canvas = Canvas::new(Rect::from_ltrb(0.0, 0.0, 32.0, 32.0));
    f(&mut canvas);
    canvas.finish()
}

fn draw(f: impl FnOnce(&mut Canvas)) -> Pixmap {
    pwart_raster::render(&record(f), 32, 32, None)
}

/// Alpha of every pixel. With black on transparent this is the coverage.
fn alpha(pixmap: &Pixmap, x: u32, y: u32) -> u8 {
    pixmap.pixel(x, y)[3]
}

#[test]
fn pixel_aligned_rect_has_hard_edges() {
    let image = draw(|c| c.draw_rect(Rect::from_ltrb(4.0, 2.0, 10.0, 6.0), &BLACK));
    for y in 0..32 {
        for x in 0..32 {
            let inside = (4..10).contains(&x) && (2..6).contains(&y);
            assert_eq!(
                alpha(&image, x, y),
                if inside { 255 } else { 0 },
                "({x}, {y})"
            );
        }
    }
}

#[test]
fn fractional_edges_get_area_coverage() {
    let image = draw(|c| c.draw_rect(Rect::from_ltrb(4.5, 2.0, 10.0, 6.25), &BLACK));
    assert_eq!(alpha(&image, 4, 3), 128); // half
    assert_eq!(alpha(&image, 5, 6), 64); // a quarter
    assert_eq!(alpha(&image, 4, 6), 32); // half of a quarter
}

#[test]
fn rects_thinner_than_a_pixel_keep_their_area() {
    let image = draw(|c| c.draw_rect(Rect::from_ltrb(4.4, 0.0, 4.6, 32.0), &BLACK));
    assert_eq!(alpha(&image, 4, 10), 51); // 0.2
    assert_eq!(alpha(&image, 3, 10), 0);
    assert_eq!(alpha(&image, 5, 10), 0);
}

#[test]
fn concat_applies_inside_the_current_transform() {
    let image = draw(|c| {
        c.concat(Affine::translate(10.0, 0.0));
        c.concat(Affine::scale(2.0, 2.0));
        c.draw_rect(Rect::from_ltrb(1.0, 1.0, 2.0, 2.0), &BLACK);
    });
    // Scaled to 2..4 first, then moved to 12..14.
    assert_eq!(alpha(&image, 12, 2), 255);
    assert_eq!(alpha(&image, 13, 3), 255);
    assert_eq!(alpha(&image, 14, 3), 0);
}

#[test]
fn restore_brings_the_transform_back() {
    let image = draw(|c| {
        c.with_save(|c| c.concat(Affine::translate(20.0, 20.0)));
        c.draw_rect(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0), &BLACK);
    });
    assert_eq!(alpha(&image, 0, 0), 255);
    assert_eq!(alpha(&image, 20, 20), 0);
}

#[test]
fn unusable_transforms_draw_nothing_until_restore() {
    for bad in [
        Affine::translate(f32::NAN, 0.0),
        Affine::scale(f32::INFINITY, 1.0),
        Affine::scale(0.0, 1.0),
    ] {
        let image = draw(|c| {
            c.with_save(|c| {
                c.concat(bad);
                c.concat(Affine::scale(2.0, 2.0));
                c.draw_rect(Rect::from_ltrb(0.0, 0.0, 32.0, 32.0), &BLACK);
            });
            c.draw_rect(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0), &BLACK);
        });
        let drawn = image.pixels().iter().filter(|p| p[3] > 0).count();
        assert_eq!(drawn, 1, "{bad:?}");
    }
}

#[test]
fn blend_modes_follow_their_formulas() {
    let full = Rect::from_ltrb(0.0, 0.0, 32.0, 32.0);
    let bottom = Paint::fill(Color::from_rgba8(100, 200, 0, 255));
    let top = Paint::fill(Color::from_rgba8(200, 100, 50, 255)).with_alpha(0.5);
    let blended = |mode| {
        draw(|c| {
            c.draw_rect(full, &bottom);
            c.draw_rect(full, &top.with_blend(mode));
        })
        .pixel(5, 5)
    };
    assert_eq!(blended(BlendMode::SrcOver), [150, 150, 25, 255]);
    assert_eq!(blended(BlendMode::Plus), [200, 250, 25, 255]);
}

/// Area of the pixel at `(x, y)` covered by a convex polygon, by clipping the
/// polygon to the pixel. Shares nothing with the renderer's formula.
fn exact_coverage(polygon: &[Point], x: u32, y: u32) -> f64 {
    let mut points: Vec<[f64; 2]> = polygon
        .iter()
        .map(|p| [f64::from(p.x) - f64::from(x), f64::from(p.y) - f64::from(y)])
        .collect();
    // Keep the side where `sign * (p[axis] - limit) >= 0`.
    for (axis, limit, sign) in [(0, 0.0, 1.0), (0, 1.0, -1.0), (1, 0.0, 1.0), (1, 1.0, -1.0)] {
        let mut kept = Vec::new();
        for i in 0..points.len() {
            let (p, q) = (points[i], points[(i + 1) % points.len()]);
            let (dp, dq) = (sign * (p[axis] - limit), sign * (q[axis] - limit));
            if dp >= 0.0 {
                kept.push(p);
            }
            if (dp >= 0.0) != (dq >= 0.0) {
                let t = dp / (dp - dq);
                kept.push([p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])]);
            }
        }
        points = kept;
    }
    let doubled: f64 = (0..points.len())
        .map(|i| (points[i], points[(i + 1) % points.len()]))
        .map(|(p, q)| p[0] * q[1] - q[0] * p[1])
        .sum();
    doubled.abs() / 2.0
}

/// Largest and total difference to the exact coverage, in units of one pixel.
fn error_against_exact(rect: Rect, transform: Affine) -> (f64, f64) {
    let image = draw(|c| {
        c.concat(transform);
        c.draw_rect(rect, &BLACK);
    });
    let polygon = rect.corners().map(|p| transform.map_point(p));
    let (mut largest, mut total) = (0.0_f64, 0.0);
    for y in 0..32 {
        for x in 0..32 {
            let actual = f64::from(alpha(&image, x, y)) / 255.0;
            let difference = actual - exact_coverage(&polygon, x, y);
            largest = largest.max(difference.abs());
            total += difference;
        }
    }
    (largest, total)
}

#[test]
fn axis_aligned_coverage_is_exact() {
    let mut random = Random::new(1);
    for _ in 0..200 {
        let rect = Rect::from_xywh(
            random.range(-5.0, 30.0),
            random.range(-5.0, 30.0),
            random.range(0.05, 20.0),
            random.range(0.05, 20.0),
        );
        let (largest, _) = error_against_exact(rect, Affine::IDENTITY);
        assert!(largest < 0.6 / 255.0, "{rect:?}: {largest}");
    }
}

/// Distance-based coverage only approximates rotated edges and corners. Over
/// 3000 random cases the largest pixel error was 0.08, and the area of a single
/// rect was off by up to 2.6%, but with no bias: 0.002 pixels on average.
#[test]
fn rotated_coverage_is_close_to_exact_and_unbiased() {
    let mut random = Random::new(2);
    let rect = Rect::from_xywh(-6.0, -4.0, 12.0, 8.0);
    let count = 500;
    let mut sum = 0.0;
    for _ in 0..count {
        let transform = Affine::scale(random.range(0.5, 1.2), random.range(0.5, 1.2))
            .then(Affine::rotate(random.range(0.0, 6.3)))
            .then(Affine::translate(
                random.range(16.0, 17.0),
                random.range(16.0, 17.0),
            ));
        let area = 12.0 * 8.0 * transform.determinant().abs();
        let (largest, total) = error_against_exact(rect, transform);
        assert!(largest < 0.1, "{transform:?}: largest {largest}");
        assert!(total.abs() < 0.04 * area, "{transform:?}: total {total}");
        sum += total;
    }
    let mean = sum / f64::from(count);
    assert!(mean.abs() < 0.05, "coverage is biased by {mean} pixels");
}
