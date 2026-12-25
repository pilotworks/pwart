use pwart_core::{
    Affine, BoxShadow, Canvas, Color, DropShadow, Filter, LayerPaint, Paint, Path, Pixmap, Point,
    RRect, Radius, Rect,
};
use pwart_raster::{PixelRect, path_mask};

const SIZE: i32 = 80;
const FULL: Rect = Rect::from_ltrb(0.0, 0.0, 80.0, 80.0);
const RED: Color = Color::new(1.0, 0.0, 0.0, 1.0);

fn draw(clear: Option<Color>, f: impl FnOnce(&mut Canvas)) -> Pixmap {
    let mut canvas = Canvas::new();
    f(&mut canvas);
    pwart_raster::render(&canvas.finish(), SIZE as u32, SIZE as u32, clear)
}

fn alpha(image: &Pixmap, x: i32, y: i32) -> f64 {
    f64::from(image.pixel(x as u32, y as u32)[3]) / 255.0
}

/// Blurs an image by the definition of the Gaussian, in two dimensions at once and
/// far beyond three standard deviations. The image is `values(x, y)`.
fn true_blur(sigma: f64, x: i32, y: i32, values: &dyn Fn(i32, i32) -> f64) -> f64 {
    let radius = (5.0 * sigma).ceil() as i32;
    let (mut sum, mut weights) = (0.0, 0.0);
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let squared = f64::from(dx * dx + dy * dy);
            let weight = (-squared / (2.0 * sigma * sigma)).exp();
            weights += weight;
            sum += weight * values(x + dx, y + dy);
        }
    }
    sum / weights
}

/// Exact coverage of a rounded rect as a function of the pixel.
fn mask_of(shape: &RRect) -> impl Fn(i32, i32) -> f64 {
    let region = PixelRect::new(-60, -60, 140, 140);
    let mask = path_mask(&Path::from_rrect(shape), None, Affine::IDENTITY, region);
    move |x: i32, y: i32| {
        let is_inside = (-60..140).contains(&x) && (-60..140).contains(&y);
        let index = || (y + 60) as usize * 200 + (x + 60) as usize;
        if is_inside {
            f64::from(mask[index()]) / 255.0
        } else {
            0.0
        }
    }
}

/// What a pixel of an ideal blur would show: the shape is drawn and blurred with
/// four times as many pixels in each direction, then averaged. With a small sigma,
/// a grid of whole pixels would be too coarse.
fn ideal_shadow(shape: &RRect, sigma: f64) -> impl Fn(i32, i32) -> f64 {
    const FINE: i32 = 4;
    const MARGIN: i32 = 40;
    let size = (SIZE + 2 * MARGIN) * FINE;
    let region = PixelRect::new(0, 0, size, size);
    let margin = MARGIN as f32;
    let to_fine = Affine::translate(margin, margin).then(Affine::scale(4.0, 4.0));
    let mask = path_mask(&Path::from_rrect(shape), None, to_fine, region);
    let mut values: Vec<f64> = mask.iter().map(|v| f64::from(*v) / 255.0).collect();

    let sigma = sigma * f64::from(FINE);
    let radius = (5.0 * sigma).ceil() as i32;
    let weight = |d: i32| (-f64::from(d * d) / (2.0 * sigma * sigma)).exp();
    let weights: Vec<f64> = (-radius..=radius).map(weight).collect();
    let sum: f64 = weights.iter().sum();
    // Blurs along x and swaps the axes, twice.
    for _ in 0..2 {
        let mut blurred = vec![0.0; values.len()];
        for y in 0..size {
            for x in 0..size {
                let total: f64 = (-radius..=radius)
                    .zip(&weights)
                    .filter(|(d, _)| (0..size).contains(&(x + d)))
                    .map(|(d, w)| w * values[(y * size + x + d) as usize])
                    .sum();
                blurred[(x * size + y) as usize] = total / sum;
            }
        }
        values = blurred;
    }
    move |x, y| {
        let (left, top) = ((x + MARGIN) * FINE, (y + MARGIN) * FINE);
        let row = |y: i32| -> f64 {
            (0..FINE)
                .map(|i| values[(y * size + left + i) as usize])
                .sum()
        };
        (0..FINE).map(|i| row(top + i)).sum::<f64>() / f64::from(FINE * FINE)
    }
}

fn shadow(sigma: f32) -> BoxShadow {
    BoxShadow {
        offset: Point::new(0.0, 0.0),
        blur_sigma: sigma,
        spread: 0.0,
        color: Color::BLACK,
        inset: false,
    }
}

/// The formula in strips against a real blur of the real shape.
#[test]
fn box_shadows_match_a_real_blur() {
    let rect = Rect::from_ltrb(20.3, 24.6, 61.0, 55.5);
    let shapes = [
        ("square", RRect::uniform(rect, 0.0)),
        ("small corners", RRect::uniform(rect, 3.0)),
        ("pill", RRect::uniform(rect, 50.0)),
        (
            "mixed",
            RRect::new(
                rect,
                [
                    Radius::new(20.0, 8.0),
                    Radius::ZERO,
                    Radius::new(6.0, 20.0),
                    Radius::circular(10.0),
                ],
            ),
        ),
    ];
    for (name, shape) in shapes {
        for sigma in [1.0, 3.0, 8.0] {
            let expected = ideal_shadow(&shape, f64::from(sigma));
            // The part below the box is not drawn, so move the box away.
            let far = RRect::new(
                Rect::from_ltrb(rect.left - 500.0, rect.top, rect.right - 500.0, rect.bottom),
                shape.radii,
            );
            let mut shadow = shadow(sigma);
            shadow.offset.x = 500.0;
            let image = draw(None, |c| c.draw_box_shadow(&far, &shadow));
            let mut largest = 0.0_f64;
            for y in 0..SIZE {
                for x in 0..SIZE {
                    largest = largest.max((alpha(&image, x, y) - expected(x, y)).abs());
                }
            }
            println!("{name} {sigma}: {largest:.4}");
            // The specification allows 5%.
            assert!(largest < 0.012, "{name} {sigma}: {largest}");
        }
    }
}

#[test]
fn box_shadows_stay_out_of_the_box() {
    let shape = RRect::uniform(Rect::from_ltrb(20.0, 20.0, 60.0, 60.0), 8.0);
    let outer = draw(None, |c| c.draw_box_shadow(&shape, &shadow(5.0)));
    assert_eq!(outer.pixel(40, 40), [0; 4]);
    assert!(alpha(&outer, 15, 40) > 0.1);

    let inner = BoxShadow {
        inset: true,
        ..shadow(5.0)
    };
    let inner = draw(None, |c| c.draw_box_shadow(&shape, &inner));
    assert_eq!(inner.pixel(15, 40), [0; 4]);
    // Darkest at the edge, nothing left in the middle.
    assert!(alpha(&inner, 20, 40) > 0.4 && alpha(&inner, 40, 40) < 0.01);
}

/// `box-shadow: 0 0 0 1px` is a popular way to draw a crisp outline.
#[test]
fn shadows_without_blur_are_sharp() {
    let shape = RRect::uniform(Rect::from_ltrb(20.0, 20.0, 60.0, 60.0), 0.0);
    let ring = BoxShadow {
        spread: 1.0,
        ..shadow(0.0)
    };
    let image = draw(None, |c| c.draw_box_shadow(&shape, &ring));
    let row: Vec<u8> = (17..23).map(|x| image.pixel(x, 40)[3]).collect();
    assert_eq!(row, [0, 0, 255, 0, 0, 0]);
}

#[test]
fn an_inset_shadow_without_a_hole_fills_the_box() {
    let shape = RRect::uniform(Rect::from_ltrb(20.0, 20.0, 60.0, 60.0), 8.0);
    let closed = BoxShadow {
        spread: 30.0,
        inset: true,
        ..shadow(3.0)
    };
    let image = draw(None, |c| c.draw_box_shadow(&shape, &closed));
    assert_eq!(alpha(&image, 40, 40), 1.0);
    // An outer shadow that shrinks to nothing is nothing.
    let gone = BoxShadow {
        spread: -30.0,
        ..shadow(3.0)
    };
    let image = draw(None, |c| c.draw_box_shadow(&shape, &gone));
    assert!(image.pixels().iter().all(|p| *p == [0; 4]));
}

fn blur(sigma: f32) -> LayerPaint {
    LayerPaint::new().with_filter(Filter::Blur(sigma))
}

#[test]
fn blurs_match_the_definition_and_are_centered() {
    let shape = RRect::uniform(Rect::from_ltrb(25.0, 30.0, 55.0, 50.0), 6.0);
    let mask = mask_of(&shape);
    for sigma in [0.5, 2.0, 7.0] {
        let image = draw(None, |c| {
            c.with_layer(None, &blur(sigma), |c| {
                c.draw_path(&Path::from_rrect(&shape), &Paint::solid(Color::BLACK));
            });
        });
        for y in (0..SIZE).step_by(3) {
            for x in (0..SIZE).step_by(3) {
                let expected = true_blur(f64::from(sigma), x, y, &mask);
                let difference = (alpha(&image, x, y) - expected).abs();
                assert!(difference < 0.008, "{sigma} at ({x}, {y}): {difference}");
            }
        }
        // The shape is symmetric around (40, 40), so the blur must be, too.
        for y in 0..SIZE {
            for x in 0..SIZE {
                let mirrored = image.pixel((SIZE - 1 - x) as u32, (SIZE - 1 - y) as u32);
                let pixel = image.pixel(x as u32, y as u32);
                assert!(pixel[3].abs_diff(mirrored[3]) <= 1, "{sigma} at ({x}, {y})");
            }
        }
    }
}

/// Transparent black around the content must not make its color darker.
#[test]
fn blurred_edges_keep_their_color() {
    let image = draw(None, |c| {
        c.with_layer(None, &blur(4.0), |c| {
            c.draw_rect(Rect::from_ltrb(20.0, 20.0, 60.0, 60.0), &Paint::solid(RED));
        });
    });
    for [r, g, b, a] in image.pixels() {
        assert_eq!((*r, *g, *b), (*a, 0, 0));
    }
}

/// Something just outside of the screen, or of a clip, still shines into it.
#[test]
fn blurs_include_what_cannot_be_seen() {
    let whole = |c: &mut Canvas| {
        c.draw_rect(
            Rect::from_ltrb(-50.0, -50.0, 200.0, 200.0),
            &Paint::solid(RED),
        )
    };
    let image = draw(None, |c| c.with_layer(None, &blur(5.0), whole));
    assert!(image.pixels().iter().all(|p| *p == [255, 0, 0, 255]));
    let image = draw(None, |c| {
        c.clip_rect(Rect::from_ltrb(30.0, 30.0, 50.0, 50.0));
        c.with_layer(None, &blur(5.0), whole);
    });
    assert_eq!(image.pixel(30, 30), [255, 0, 0, 255]);
    assert_eq!(image.pixel(29, 30), [0; 4]);
}

#[test]
fn drop_shadows_follow_the_shape_and_lie_behind_it() {
    let shadow = Filter::DropShadow(DropShadow {
        offset: Point::new(10.0, 5.0),
        blur_sigma: 0.0,
        color: Color::new(0.0, 0.0, 1.0, 0.5),
    });
    let layer = LayerPaint::new().with_filter(shadow);
    let image = draw(None, |c| {
        c.concat(Affine::scale(2.0, 1.0));
        c.with_layer(None, &layer, |c| {
            c.draw_rect(Rect::from_ltrb(5.0, 10.0, 15.0, 30.0), &Paint::solid(RED));
        });
    });
    // The offset is scaled like everything else: the shadow is at 30..50, 15..35.
    assert_eq!(image.pixel(15, 20), [255, 0, 0, 255]);
    assert_eq!(image.pixel(40, 20), [0, 0, 128, 128]);
    assert_eq!(image.pixel(49, 34), [0, 0, 128, 128]);
    assert_eq!(image.pixel(50, 34), [0; 4]);
    assert_eq!(image.pixel(40, 14), [0; 4]);
}

#[test]
fn color_filters_work_on_straight_colors() {
    let filtered = |filter: Filter, color: Color| {
        draw(None, |c| {
            c.with_layer(None, &LayerPaint::new().with_filter(filter), |c| {
                c.draw_rect(FULL, &Paint::solid(color));
            });
        })
        .pixel(5, 5)
    };
    let half_red = Color::new(1.0, 0.0, 0.0, 0.5);
    // Cyan at half alpha, premultiplied.
    assert_eq!(filtered(Filter::invert(1.0), half_red), [0, 128, 128, 128]);
    assert_eq!(filtered(Filter::opacity(0.5), RED), [128, 0, 0, 128]);
    assert_eq!(filtered(Filter::brightness(0.5), RED), [128, 0, 0, 255]);
    assert_eq!(
        filtered(Filter::brightness(9.0), half_red),
        [128, 0, 0, 128]
    );
    assert_eq!(filtered(Filter::grayscale(1.0), RED), [54, 54, 54, 255]);
}

#[test]
fn filters_run_in_order() {
    let run = |filters: [Filter; 2]| {
        let [first, second] = filters;
        let layer = LayerPaint::new().with_filter(first).with_filter(second);
        draw(None, |c| {
            c.with_layer(None, &layer, |c| c.draw_rect(FULL, &Paint::solid(RED)));
        })
        .pixel(5, 5)
    };
    let (invert, dim) = (Filter::invert(1.0), Filter::brightness(0.5));
    assert_eq!(run([invert.clone(), dim.clone()]), [0, 128, 128, 255]);
    assert_eq!(run([dim, invert]), [128, 255, 255, 255]);
}

/// The mirrored edge: colors from outside of the shape do not leak in, and a
/// uniform area stays exactly as it is.
#[test]
fn backdrop_filters_only_see_and_change_the_shape() {
    let shape = RRect::uniform(Rect::from_ltrb(20.0, 20.0, 60.0, 60.0), 0.0);
    let image = draw(Some(RED), |c| {
        c.draw_rect(shape.rect, &Paint::solid(Color::WHITE));
        c.draw_rect(
            Rect::from_ltrb(20.0, 20.0, 40.0, 60.0),
            &Paint::solid(Color::BLACK),
        );
        c.filter_backdrop(&shape, &[Filter::Blur(4.0)]);
    });
    assert_eq!(image.pixel(19, 40), [255, 0, 0, 255]);
    assert_eq!(image.pixel(20, 40), [0, 0, 0, 255], "red leaked in");
    assert_eq!(image.pixel(59, 59), [255; 4]);
    // The edge in the middle is blurred, and still in the middle.
    let [left, right] = [39, 40].map(|x| image.pixel(x, 40)[0]);
    assert!(
        left > 100 && right < 155 && left.abs_diff(255 - right) <= 1,
        "{left} {right}"
    );
}
