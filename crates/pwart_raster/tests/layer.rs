use pwart_core::{Affine, BlendMode, Canvas, Color, LayerPaint, Paint, Pixmap, RRect, Rect};
use pwart_testing::Random;

const FULL: Rect = Rect::from_ltrb(0.0, 0.0, 16.0, 16.0);
const RED: Color = Color::new(1.0, 0.0, 0.0, 1.0);
const BLUE: Color = Color::new(0.0, 0.0, 1.0, 1.0);

fn draw(clear: Option<Color>, f: impl FnOnce(&mut Canvas)) -> Pixmap {
    let mut canvas = Canvas::new();
    f(&mut canvas);
    pwart_raster::render(&canvas.finish(), 16, 16, clear)
}

fn square(left: f32, right: f32) -> Rect {
    Rect::from_ltrb(left, 0.0, right, 16.0)
}

/// Corner cases first: pure colors, black, white, transparent.
fn random_rgba(random: &mut Random, round: u32) -> [u8; 4] {
    [0; 4].map(|_| {
        if round < 100 {
            [0, 255][(random.next_u64() % 2) as usize]
        } else {
            random.next_u64() as u8
        }
    })
}

/// What drawing `source` onto `backdrop` gives.
fn blend_colors(source: [u8; 4], backdrop: [u8; 4], mode: BlendMode) -> [u8; 4] {
    let paint = |[r, g, b, a]: [u8; 4]| Paint::solid(Color::from_rgba8(r, g, b, a));
    let image = draw(None, |c| {
        c.draw_rect(FULL, &paint(backdrop));
        c.draw_rect(FULL, &paint(source).with_blend(mode));
    });
    image.pixel(5, 5)
}

fn assert_close(actual: [u8; 4], expected: [u8; 4], context: std::fmt::Arguments<'_>) {
    let is_close = (0..4).all(|i| actual[i].abs_diff(expected[i]) <= 2);
    assert!(is_close, "{context}: {actual:?}, expected {expected:?}");
}

/// Skia's formulas were written by other people from the same sources.
#[test]
fn blend_modes_match_tiny_skia() {
    use tiny_skia::BlendMode as Skia;
    let modes = [
        Skia::Clear,
        Skia::Source,
        Skia::Destination,
        Skia::SourceOver,
        Skia::DestinationOver,
        Skia::SourceIn,
        Skia::DestinationIn,
        Skia::SourceOut,
        Skia::DestinationOut,
        Skia::SourceAtop,
        Skia::DestinationAtop,
        Skia::Xor,
        Skia::Plus,
        Skia::Multiply,
        Skia::Screen,
        Skia::Overlay,
        Skia::Darken,
        Skia::Lighten,
        Skia::ColorDodge,
        Skia::ColorBurn,
        Skia::HardLight,
        Skia::SoftLight,
        Skia::Difference,
        Skia::Exclusion,
    ];
    let mut random = Random::new(1);
    // The last four modes are checked below. In tiny-skia 0.12, `clip_color` does
    // not cut off negative values, unlike Skia itself and the specification.
    for (mode, skia_mode) in BlendMode::ALL.into_iter().zip(modes) {
        for round in 0..300 {
            let source = random_rgba(&mut random, round);
            let backdrop = random_rgba(&mut random, round);

            let mut pixmap = tiny_skia::Pixmap::new(16, 16).unwrap();
            let [r, g, b, a] = backdrop;
            pixmap.fill(tiny_skia::Color::from_rgba8(r, g, b, a));
            let mut paint = tiny_skia::Paint {
                blend_mode: skia_mode,
                force_hq_pipeline: true,
                ..Default::default()
            };
            let [r, g, b, a] = source;
            paint.set_color_rgba8(r, g, b, a);
            let rect = tiny_skia::Rect::from_xywh(0.0, 0.0, 16.0, 16.0).unwrap();
            pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
            let pixel = pixmap.pixel(5, 5).unwrap();

            assert_close(
                blend_colors(source, backdrop, mode),
                [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()],
                format_args!("{mode:?} of {source:?} on {backdrop:?}"),
            );
        }
    }
}

/// Follows the pseudocode of the specification line by line, including the
/// sorting that the renderer avoids.
#[test]
fn hue_and_its_relatives_match_the_specification() {
    fn lum(c: [f64; 3]) -> f64 {
        0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
    }
    fn sorted(c: [f64; 3]) -> [usize; 3] {
        let mut order = [0, 1, 2];
        order.sort_by(|a, b| c[*a].total_cmp(&c[*b]));
        order
    }
    fn sat(c: [f64; 3]) -> f64 {
        let [min, _, max] = sorted(c);
        c[max] - c[min]
    }
    fn set_sat(mut c: [f64; 3], s: f64) -> [f64; 3] {
        let [min, mid, max] = sorted(c);
        if c[max] > c[min] {
            c[mid] = ((c[mid] - c[min]) * s) / (c[max] - c[min]);
            c[max] = s;
        } else {
            c[mid] = 0.0;
            c[max] = 0.0;
        }
        c[min] = 0.0;
        c
    }
    fn set_lum(c: [f64; 3], l: f64) -> [f64; 3] {
        let d = l - lum(c);
        let mut c = c.map(|v| v + d);
        let l = lum(c);
        let [min, _, max] = sorted(c);
        let (n, x) = (c[min], c[max]);
        if n < 0.0 {
            c = c.map(|v| l + ((v - l) * l) / (l - n));
        }
        if x > 1.0 {
            c = c.map(|v| l + ((v - l) * (1.0 - l)) / (x - l));
        }
        c
    }
    let mut random = Random::new(2);
    for round in 0..500 {
        let source = random_rgba(&mut random, round);
        let mut backdrop = random_rgba(&mut random, round);
        // Rounding a translucent backdrop to 8 bits can change its hue a lot.
        backdrop[3] = 255;
        let [cs, cb] = [source, backdrop].map(|c| [c[0], c[1], c[2]].map(|v| f64::from(v) / 255.0));
        let alpha = f64::from(source[3]) / 255.0;
        for (mode, mixed) in [
            (BlendMode::Hue, set_lum(set_sat(cs, sat(cb)), lum(cb))),
            (
                BlendMode::Saturation,
                set_lum(set_sat(cb, sat(cs)), lum(cb)),
            ),
            (BlendMode::Color, set_lum(cs, lum(cb))),
            (BlendMode::Luminosity, set_lum(cb, lum(cs))),
        ] {
            let expected = [0, 1, 2]
                .map(|i| ((cb[i] * (1.0 - alpha) + mixed[i] * alpha) * 255.0).round() as u8);
            assert_close(
                blend_colors(source, backdrop, mode),
                [expected[0], expected[1], expected[2], 255],
                format_args!("{mode:?} of {source:?} on {backdrop:?}"),
            );
        }
    }
}

#[test]
fn half_covered_pixels_are_halfway_between_before_and_after() {
    let bottom = Color::from_rgba8(200, 120, 40, 200);
    let top = Paint::solid(Color::from_rgba8(60, 220, 130, 160));
    for mode in BlendMode::ALL {
        let blended = |rect| {
            draw(None, |c| {
                c.draw_rect(FULL, &Paint::solid(bottom));
                c.draw_rect(rect, &top.clone().with_blend(mode));
            })
            .pixel(4, 4)
        };
        let before = blended(square(10.0, 11.0));
        let after = blended(FULL);
        let half = blended(square(4.5, 8.0));
        // The sum is cut off at 1, so half of it is more than half of the result.
        if mode == BlendMode::Plus {
            continue;
        }
        for i in 0..4 {
            let expected = (f64::from(before[i]) + f64::from(after[i])) / 2.0;
            assert!((f64::from(half[i]) - expected).abs() <= 1.0, "{mode:?}");
        }
    }
}

#[test]
fn group_opacity_does_not_let_shapes_show_through_each_other() {
    let half = LayerPaint::new().with_alpha(0.5);
    let shapes = |c: &mut Canvas, alpha: f32| {
        c.draw_rect(square(0.0, 10.0), &Paint::solid(RED).with_alpha(alpha));
        c.draw_rect(square(6.0, 16.0), &Paint::solid(BLUE).with_alpha(alpha));
    };
    let group = draw(Some(Color::WHITE), |c| {
        c.with_layer(None, &half, |c| shapes(c, 1.0))
    });
    let single = draw(Some(Color::WHITE), |c| shapes(c, 0.5));
    // The same where nothing overlaps.
    assert_eq!(group.pixel(2, 2), [255, 128, 128, 255]);
    assert_eq!(single.pixel(2, 2), [255, 128, 128, 255]);
    // In the overlap, only the upper shape is visible in the group.
    assert_eq!(group.pixel(8, 8), [128, 128, 255, 255]);
    assert_eq!(single.pixel(8, 8), [128, 64, 192, 255]);
}

#[test]
fn a_plain_layer_changes_nothing() {
    let content = |c: &mut Canvas| {
        c.concat(Affine::rotate(0.3));
        c.draw_rect(square(3.0, 9.0), &Paint::solid(RED).with_alpha(0.6));
    };
    let direct = draw(Some(BLUE), content);
    let layered = draw(Some(BLUE), |c| {
        c.with_layer(None, &LayerPaint::new(), content)
    });
    for (a, b) in direct.pixels().iter().zip(layered.pixels()) {
        assert!((0..4).all(|i| a[i].abs_diff(b[i]) <= 1), "{a:?} != {b:?}");
    }
}

/// An outer clip with a soft edge applies once, to the finished layer. If it also
/// applied to the content, the edge would be a quarter instead of a half.
#[test]
fn outer_clips_apply_once_and_to_the_whole_layer() {
    let image = draw(None, |c| {
        c.clip_rect(square(4.5, 12.0));
        c.with_layer(None, &LayerPaint::new(), |c| {
            c.draw_rect(FULL, &Paint::solid(RED));
            c.draw_rect(FULL, &Paint::solid(BLUE));
        });
    });
    assert_eq!(image.pixel(4, 4), [0, 0, 128, 128]);
    assert_eq!(image.pixel(3, 4), [0; 4]);
}

#[test]
fn clips_inside_a_layer_end_with_it() {
    let image = draw(None, |c| {
        c.with_layer(None, &LayerPaint::new(), |c| {
            c.draw_rect(square(0.0, 2.0), &Paint::solid(RED));
            c.clip_rrect(&RRect::uniform(square(8.0, 16.0), 4.0));
            c.draw_rect(FULL, &Paint::solid(BLUE));
        });
        c.draw_rect(square(4.0, 6.0), &Paint::solid(RED));
    });
    // What was drawn before the clip stays.
    assert_eq!(image.pixel(1, 1), [255, 0, 0, 255]);
    assert_eq!(image.pixel(5, 5), [255, 0, 0, 255]);
    assert_eq!(image.pixel(12, 8), [0, 0, 255, 255]);
    assert_eq!(image.pixel(8, 0), [0; 4]);
}

/// How CSS masks work: the mask keeps only what it covers.
#[test]
fn a_layer_can_be_a_mask() {
    let mask = LayerPaint::new().with_blend(BlendMode::DstIn);
    let image = draw(None, |c| {
        c.draw_rect(FULL, &Paint::solid(RED));
        c.with_layer(None, &mask, |c| {
            c.draw_rect(square(4.0, 8.0), &Paint::solid(Color::BLACK));
        });
    });
    assert_eq!(image.pixel(5, 5), [255, 0, 0, 255]);
    assert_eq!(image.pixel(12, 5), [0; 4], "not covered by the mask");
}

#[test]
fn bounds_cut_the_layer_to_whole_pixels() {
    let mask = LayerPaint::new().with_blend(BlendMode::DstIn);
    let image = draw(None, |c| {
        c.draw_rect(FULL, &Paint::solid(RED));
        // Rounded out to 4..9. Nothing changes outside, not even with a mode that
        // would erase it.
        c.with_layer(Some(square(4.4, 8.2)), &mask, |_| {});
    });
    let alphas: Vec<u8> = (0..16).map(|x| image.pixel(x, 3)[3]).collect();
    let expected: Vec<u8> = (0..16)
        .map(|x| if (4..9).contains(&x) { 0 } else { 255 })
        .collect();
    assert_eq!(alphas, expected);
}

#[test]
fn unusable_bounds_hide_the_layer() {
    for bounds in [
        Rect::from_ltrb(5.0, 5.0, 5.0, 9.0),
        Rect::from_ltrb(f32::NAN, 0.0, 9.0, 9.0),
    ] {
        let image = draw(None, |c| {
            c.with_layer(Some(bounds), &LayerPaint::new(), |c| {
                c.draw_rect(FULL, &Paint::solid(RED));
            });
        });
        assert!(image.pixels().iter().all(|p| *p == [0; 4]));
    }
}
