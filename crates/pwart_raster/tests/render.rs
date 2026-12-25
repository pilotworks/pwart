use pwart_core::{
    Affine, AlphaType, BlendMode, Canvas, Color, Image, Paint, Picture, Pixmap, Point, RRect,
    Radius, Rect, Sampling, Shader, Stop, TileMode,
};
use pwart_testing::{Random, Tolerance, assert_images_match, scenes, strange_picture};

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
            c.draw_rect(full, &top.clone().with_blend(mode));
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

/// Coverage of a shape by testing 32 x 32 points in every pixel. `inside` works
/// in local space and shares nothing with the renderer.
fn sampled_coverage(transform: Affine, x: u32, y: u32, inside: impl Fn(f64, f64) -> bool) -> f64 {
    const N: u32 = 32;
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
    let mut hits = 0;
    for j in 0..N {
        for i in 0..N {
            let at = |p: u32, k: u32| f64::from(p) + (f64::from(k) + 0.5) / f64::from(N);
            let (dx, dy) = (at(x, i) - e, at(y, j) - f);
            hits += u32::from(inside((d * dx - c * dy) / det, (a * dy - b * dx) / det));
        }
    }
    f64::from(hits) / f64::from(N * N)
}

fn is_inside(shape: &RRect, x: f64, y: f64) -> bool {
    let r = shape.rect;
    let [left, top, right, bottom] = [r.left, r.top, r.right, r.bottom].map(f64::from);
    if x < left || x > right || y < top || y > bottom {
        return false;
    }
    let [tl, tr, br, bl] = shape.radii.map(|r| (f64::from(r.x), f64::from(r.y)));
    // Distances into the shape from the two edges meeting at each corner.
    [
        (tl, x - left, y - top),
        (tr, right - x, y - top),
        (br, right - x, bottom - y),
        (bl, x - left, bottom - y),
    ]
    .into_iter()
    .all(|((rx, ry), dx, dy)| {
        dx >= rx || dy >= ry || ((rx - dx) / rx).powi(2) + ((ry - dy) / ry).powi(2) <= 1.0
    })
}

/// Largest and mean pixel error over the pixels touched by an edge.
fn rrect_error(shape: &RRect, transform: Affine) -> (f64, f64) {
    let image = draw(|c| {
        c.concat(transform);
        c.draw_rrect(shape, &BLACK);
    });
    let shape = shape.normalized();
    let (mut largest, mut total, mut count) = (0.0_f64, 0.0, 0.0);
    for y in 0..32 {
        for x in 0..32 {
            let actual = f64::from(alpha(&image, x, y)) / 255.0;
            let expected = sampled_coverage(transform, x, y, |x, y| is_inside(&shape, x, y));
            if expected > 0.0 && expected < 1.0 {
                count += 1.0;
                total += actual - expected;
            }
            largest = largest.max((actual - expected).abs());
        }
    }
    (largest, total / f64::max(count, 1.0))
}

/// This is what "stays sharp" means: the edge is as wide as real coverage makes
/// it, whatever the transform.
#[test]
fn rounded_corners_stay_sharp_under_any_transform() {
    let circle = RRect::uniform(Rect::from_ltrb(-10.0, -10.0, 10.0, 10.0), 10.0);
    let mixed = RRect::new(
        Rect::from_ltrb(-12.0, -8.0, 12.0, 8.0),
        [
            Radius::new(12.0, 4.0),
            Radius::circular(3.0),
            Radius::ZERO,
            Radius::circular(8.0),
        ],
    );
    let transforms = [
        ("identity", Affine::IDENTITY),
        ("rotated", Affine::rotate(0.5)),
        ("wide", Affine::scale(1.2, 0.4)),
        ("tall", Affine::scale(0.3, 1.3)),
        ("skewed", Affine::skew(0.5, 0.2)),
        (
            "all at once",
            Affine::scale(1.3, 0.6)
                .then(Affine::skew(0.3, 0.0))
                .then(Affine::rotate(0.8)),
        ),
    ];
    for (shape_name, shape) in [("circle", circle), ("mixed", mixed)] {
        for (name, transform) in transforms {
            let transform = transform.then(Affine::translate(16.2, 15.7));
            let (largest, mean) = rrect_error(&shape, transform);
            println!("{shape_name} {name}: largest {largest:.3} mean {mean:.4}");
            assert!(largest < 0.12, "{shape_name} {name}: largest {largest}");
            assert!(mean.abs() < 0.02, "{shape_name} {name}: mean {mean}");
        }
    }
}

#[test]
fn borders_leave_nothing_where_the_edges_coincide() {
    // Only a left border: the other three edges of the hole match the outside.
    let outer = RRect::uniform(Rect::from_ltrb(2.5, 2.5, 20.5, 20.5), 0.0);
    let inner = RRect::uniform(Rect::from_ltrb(6.0, 2.5, 20.5, 20.5), 0.0);
    let image = draw(|c| c.draw_drrect(&outer, &inner, &BLACK));
    assert_eq!(alpha(&image, 4, 10), 255);
    for (x, y) in [(20, 10), (12, 2), (12, 20), (12, 12)] {
        assert_eq!(alpha(&image, x, y), 0, "({x}, {y})");
    }
}

#[test]
fn aligned_clips_along_the_same_edge_fade_it_once() {
    let clip = Rect::from_ltrb(4.5, 0.0, 20.0, 32.0);
    let full = Rect::from_ltrb(0.0, 0.0, 32.0, 32.0);
    let image = draw(|c| {
        c.clip_rect(clip);
        c.clip_rect(clip);
        c.draw_rect(full, &BLACK);
    });
    assert_eq!(alpha(&image, 4, 5), 128);
    assert_eq!(alpha(&image, 3, 5), 0);
    assert_eq!(alpha(&image, 19, 5), 255);
    assert_eq!(alpha(&image, 20, 5), 0);
}

#[test]
fn clips_keep_their_own_transform_and_end_at_restore() {
    let full = Rect::from_ltrb(0.0, 0.0, 32.0, 32.0);
    let image = draw(|c| {
        c.with_save(|c| {
            c.with_save(|_| {});
            c.concat(Affine::translate(10.0, 0.0));
            c.clip_rrect(&RRect::uniform(Rect::from_ltrb(0.0, 0.0, 10.0, 10.0), 5.0));
            c.concat(Affine::translate(-10.0, 0.0));
            c.draw_rect(full, &BLACK);
        });
        c.draw_rect(Rect::from_ltrb(0.0, 30.0, 1.0, 31.0), &BLACK);
    });
    assert_eq!(alpha(&image, 15, 5), 255);
    assert_eq!(alpha(&image, 10, 0), 0); // cut off by the rounded corner
    assert_eq!(alpha(&image, 5, 5), 0);
    assert_eq!(alpha(&image, 0, 30), 255);
}

#[test]
fn empty_clips_hide_everything() {
    let full = Rect::from_ltrb(0.0, 0.0, 32.0, 32.0);
    for hide in [
        |c: &mut Canvas| c.clip_rect(Rect::from_ltrb(5.0, 5.0, 5.0, 9.0)),
        |c: &mut Canvas| c.clip_rect(Rect::from_ltrb(f32::NAN, 5.0, 5.0, 9.0)),
        |c: &mut Canvas| {
            c.clip_rect(Rect::from_ltrb(0.0, 0.0, 9.0, 9.0));
            c.clip_rect(Rect::from_ltrb(12.0, 0.0, 20.0, 9.0));
        },
    ] {
        let image = draw(|c| {
            hide(c);
            c.draw_rect(full, &BLACK);
        });
        assert!(image.pixels().iter().all(|p| *p == [0; 4]));
    }
}

fn gradient_stops(stops: &[(f32, Color)]) -> std::sync::Arc<[Stop]> {
    stops.iter().map(|(o, c)| Stop::new(*o, *c)).collect()
}

fn fill_with(shader: Shader) -> Pixmap {
    let full = Rect::from_ltrb(0.0, 0.0, 32.0, 32.0);
    draw(|c| c.draw_rect(full, &Paint::new(shader)))
}

fn horizontal(end: f32, stops: &[(f32, Color)], tile: TileMode) -> Pixmap {
    fill_with(Shader::LinearGradient {
        start: Point::new(0.0, 0.0),
        end: Point::new(end, 0.0),
        stops: gradient_stops(stops),
        tile,
    })
}

const RED: Color = Color::new(1.0, 0.0, 0.0, 1.0);

#[test]
fn fading_to_transparent_keeps_the_hue() {
    // `transparent` is transparent black. Interpolating it without
    // premultiplying would darken the middle.
    let image = horizontal(
        32.0,
        &[(0.0, RED), (1.0, Color::TRANSPARENT)],
        TileMode::Clamp,
    );
    for x in 0..32 {
        let [r, g, b, a] = image.pixel(x, 0);
        assert_eq!((r, g, b), (a, 0, 0), "at {x}: not pure red");
    }
    assert_eq!(image.pixel(15, 0)[3], 131); // 255 * (1 - 15.5 / 32)
}

/// Alphas of 0 and 1 alone would not notice a missing or late premultiply.
#[test]
fn translucent_stops_are_premultiplied_before_mixing() {
    let faint = Color::new(1.0, 0.0, 0.0, 0.2);
    let blue = Color::new(0.0, 0.0, 1.0, 1.0);
    let flat = horizontal(32.0, &[(0.0, faint), (1.0, faint)], TileMode::Clamp);
    assert_eq!(flat.pixel(10, 0), [51, 0, 0, 51]);
    // Halfway: (0.2, 0, 0, 0.2) and (0, 0, 1, 1) average to (0.1, 0, 0.5, 0.6).
    let mixed = horizontal(33.0, &[(0.0, faint), (1.0, blue)], TileMode::Clamp);
    assert_eq!(mixed.pixel(16, 0), [26, 0, 128, 153]);
}

#[test]
fn gradient_tile_modes() {
    let stops = [(0.0, Color::BLACK), (1.0, RED)];
    let red = |tile| {
        let image = horizontal(8.0, &stops, tile);
        [1, 9, 17].map(|x| image.pixel(x, 0)[0])
    };
    let near_start = 48; // 1.5 / 8
    assert_eq!(red(TileMode::Clamp), [near_start, 255, 255]);
    assert_eq!(red(TileMode::Repeat), [near_start; 3]);
    assert_eq!(
        red(TileMode::Mirror),
        [near_start, 255 - near_start, near_start]
    );
    let decal = horizontal(8.0, &stops, TileMode::Decal);
    assert_eq!(decal.pixel(7, 0)[3], 255);
    assert_eq!(decal.pixel(8, 0), [0; 4]);
}

#[test]
fn stops_with_the_same_offset_make_a_hard_edge() {
    let stops = [
        (0.0, RED),
        (0.5, RED),
        (0.5, Color::BLACK),
        (1.0, Color::BLACK),
    ];
    let image = horizontal(32.0, &stops, TileMode::Clamp);
    assert_eq!(image.pixel(15, 0), [255, 0, 0, 255]);
    assert_eq!(image.pixel(16, 0), [0, 0, 0, 255]);
}

#[test]
fn radial_and_conic_gradients_point_the_right_way() {
    let stops = gradient_stops(&[(0.0, Color::BLACK), (1.0, RED)]);
    let center = Point::new(16.0, 16.0);
    let radial = fill_with(Shader::RadialGradient {
        center,
        radius: Radius::new(16.0, 8.0),
        stops: stops.clone(),
        tile: TileMode::Clamp,
    });
    assert!(radial.pixel(16, 16)[0] < 20);
    assert_eq!(radial.pixel(16, 26)[0], 255); // outside the short radius
    assert!(radial.pixel(26, 16)[0] < 180); // inside the long one

    let conic = fill_with(Shader::ConicGradient {
        center,
        start_angle: 0.0,
        stops,
    });
    // Starts at the right and turns clockwise: right, bottom, left, top.
    let quarters = [(30, 16), (15, 30), (1, 15), (16, 1)].map(|(x, y)| conic.pixel(x, y)[0]);
    for (actual, expected) in quarters.into_iter().zip([0, 64, 128, 191]) {
        assert!(u8::abs_diff(actual, expected) <= 6, "{quarters:?}");
    }
}

/// 2 x 2: red, green / blue, white.
fn four_colors() -> Image {
    let pixels = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 255, 255],
    ];
    Image::from_rgba8(2, 2, pixels.concat(), AlphaType::Unpremultiplied).unwrap()
}

#[test]
fn images_are_stretched_over_the_destination() {
    let src = Rect::from_ltrb(0.0, 0.0, 2.0, 2.0);
    let dst = Rect::from_ltrb(4.0, 4.0, 24.0, 14.0);
    let stretch = |sampling| draw(|c| c.draw_image(&four_colors(), src, dst, sampling, &BLACK));
    let nearest = stretch(Sampling::Nearest);
    assert_eq!(nearest.pixel(4, 4), [255, 0, 0, 255]);
    assert_eq!(nearest.pixel(13, 8), [255, 0, 0, 255]);
    assert_eq!(nearest.pixel(14, 8), [0, 255, 0, 255]);
    assert_eq!(nearest.pixel(13, 9), [0, 0, 255, 255]);
    assert_eq!(nearest.pixel(24, 9), [0; 4]);

    let linear = stretch(Sampling::Linear);
    assert_eq!(linear.pixel(4, 4), [255, 0, 0, 255]); // clamped at the edge
    let [r, g, b, a] = linear.pixel(13, 4);
    assert_eq!((b, a), (0, 255));
    assert_eq!((r, g), (140, 115)); // 9.5 / 20 * 2 texels, minus half a texel: 0.45
}

#[test]
fn neighbors_outside_the_source_do_not_bleed_in() {
    let only_red = Rect::from_ltrb(0.0, 0.0, 1.0, 1.0);
    let dst = Rect::from_ltrb(0.0, 0.0, 32.0, 32.0);
    let image = draw(|c| c.draw_image(&four_colors(), only_red, dst, Sampling::Linear, &BLACK));
    assert!(image.pixels().iter().all(|p| *p == [255, 0, 0, 255]));
}

#[test]
fn strange_input_never_panics() {
    for seed in 0..2000 {
        pwart_raster::render(&strange_picture(seed), 4, 4, None);
    }
}

/// Drawing a picture must be the same as drawing what is in it.
#[test]
fn pictures_inside_of_pictures_look_like_their_content() {
    let small = Affine::scale(0.4, 0.4);
    // Large numbers of commands, and nothing that others do not have as well.
    let skipped = ["grid_10000", "nested_pictures"];
    let scenes: Vec<_> = scenes::ALL
        .iter()
        .filter(|scene| !skipped.contains(&scene.name))
        .collect();
    for pair in scenes.windows(2) {
        let record = |is_nested: bool| {
            let mut canvas = Canvas::new(Rect::default());
            canvas.concat(small);
            pair[0].record(&mut canvas);
            if is_nested {
                let mut inner = Canvas::new(Rect::default());
                pair[1].record(&mut inner);
                canvas.draw_picture(&inner.finish(), Affine::IDENTITY);
            } else {
                pair[1].record(&mut canvas);
            }
            pwart_raster::render(&canvas.finish(), 160, 120, Some(Color::WHITE))
        };
        let name = format!("nested-{}", pair[1].name);
        assert_images_match(&name, &record(false), &record(true), Tolerance::EXACT);
    }
}
