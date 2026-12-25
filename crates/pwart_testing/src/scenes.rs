//! Named scenes. Each one is drawn for a `WIDTH` x `HEIGHT` area.

use std::sync::{Arc, OnceLock};

use pwart_core::{
    Affine, AlphaType, BlendMode, Canvas, Color, Image, Paint, Picture, Point, RRect, Radius, Rect,
    Sampling, Shader, Stop, TileMode,
};

pub const WIDTH: u32 = 400;
pub const HEIGHT: u32 = 300;
pub const BACKGROUND: Color = Color::new(0.95, 0.95, 0.97, 1.0);

const BLUE: Color = Color::new(0.2, 0.4, 1.0, 1.0);
const RED: Color = Color::new(0.9, 0.2, 0.25, 1.0);
const GREEN: Color = Color::new(0.1, 0.7, 0.4, 1.0);

pub struct Scene {
    pub name: &'static str,
    draw: fn(&mut Canvas),
}

/// Names every scene after its function.
macro_rules! scenes {
    ($($name:ident),* $(,)?) => {
        &[$(Scene { name: stringify!($name), draw: $name }),*]
    };
}

pub const ALL: &[Scene] = scenes![
    rect_basic,
    rect_subpixel,
    rect_rotated_nonuniform_scale,
    rect_skewed,
    overlapping_alpha,
    blend_plus,
    nested_transforms,
    rect_huge,
    rrect_radii,
    rrect_transformed,
    border,
    border_uneven,
    clip_rect,
    clip_rrect_nested,
    gradient_linear,
    gradient_transparent,
    gradient_radial,
    gradient_conic,
    image_sampling,
    image_tiled,
    image_transformed,
    card,
    grid_10000,
];

pub fn find(name: &str) -> Option<&'static Scene> {
    ALL.iter().find(|scene| scene.name == name)
}

impl Scene {
    /// Records the scene with `root` as the outermost transform.
    pub fn picture(&self, root: Affine) -> Picture {
        let area = Rect::from_ltrb(0.0, 0.0, WIDTH as f32, HEIGHT as f32);
        let mut canvas = Canvas::new(root.map_rect_bounds(area));
        canvas.concat(root);
        (self.draw)(&mut canvas);
        canvas.finish()
    }
}

fn rect_basic(c: &mut Canvas) {
    c.draw_rect(
        Rect::from_xywh(40.0, 40.0, 200.0, 100.0),
        &Paint::fill(BLUE),
    );
    c.draw_rect(
        Rect::from_xywh(180.0, 110.0, 160.0, 140.0),
        &Paint::fill(RED),
    );
}

/// Fractional edges, and lines from a tenth of a pixel up to two pixels.
fn rect_subpixel(c: &mut Canvas) {
    for i in 0..20 {
        let t = i as f32 / 10.0;
        let y = 10.0 + 14.0 * i as f32;
        c.draw_rect(
            Rect::from_xywh(20.0 + t, y + t, 60.0, 8.0),
            &Paint::fill(BLUE),
        );
        c.draw_rect(Rect::from_xywh(120.0, y, 240.0, t + 0.1), &Paint::fill(RED));
        c.draw_rect(
            Rect::from_xywh(100.3 + 13.0 * i as f32, 0.0, t + 0.1, 300.0),
            &Paint::fill(GREEN).with_alpha(0.6),
        );
    }
}

fn rect_rotated_nonuniform_scale(c: &mut Canvas) {
    c.concat(Affine::translate(200.0, 150.0));
    for i in 0..6 {
        c.with_save(|c| {
            c.concat(Affine::rotate(i as f32 * 0.53));
            c.concat(Affine::scale(8.0, 0.4));
            c.draw_rect(
                Rect::from_ltrb(3.0, -20.0, 17.0, 20.0),
                &Paint::fill(BLUE).with_alpha(0.7),
            );
        });
    }
}

fn rect_skewed(c: &mut Canvas) {
    c.with_save(|c| {
        c.concat(Affine::skew(0.8, 0.0));
        c.draw_rect(
            Rect::from_xywh(20.0, 30.0, 120.0, 100.0),
            &Paint::fill(GREEN),
        );
    });
    c.concat(Affine::skew(0.3, 1.5));
    c.draw_rect(
        Rect::from_xywh(120.0, -120.0, 60.0, 80.0),
        &Paint::fill(RED),
    );
}

fn overlapping_alpha(c: &mut Canvas) {
    for i in 0..8 {
        let color = [BLUE, RED, GREEN][i % 3];
        let offset = 25.0 * i as f32;
        c.draw_rect(
            Rect::from_xywh(20.0 + offset, 20.0 + offset * 0.8, 160.0, 110.0),
            &Paint::fill(color).with_alpha(0.4),
        );
    }
}

/// Alternating blend modes that overlap, so batches have to be split.
fn blend_plus(c: &mut Canvas) {
    c.draw_rect(
        Rect::from_xywh(20.0, 20.0, 360.0, 260.0),
        &Paint::fill(Color::BLACK),
    );
    for i in 0..9 {
        let color = [BLUE, RED, GREEN][i % 3];
        let blend = [BlendMode::Plus, BlendMode::SrcOver][i % 2];
        let paint = Paint::fill(color).with_alpha(0.6).with_blend(blend);
        c.draw_rect(
            Rect::from_xywh(30.0 + 30.0 * i as f32, 40.0 + 15.0 * i as f32, 90.0, 80.0),
            &paint,
        );
    }
}

fn nested_transforms(c: &mut Canvas) {
    c.concat(Affine::translate(200.0, 150.0));
    for i in 0..12 {
        c.concat(Affine::rotate(0.2));
        c.concat(Affine::scale(0.85, 0.85));
        let color = [BLUE, RED, GREEN][i % 3];
        c.draw_rect(
            Rect::from_ltrb(-160.0, -120.0, 160.0, 120.0),
            &Paint::fill(color),
        );
    }
}

/// Much larger than the target, as page backgrounds often are.
fn rect_huge(c: &mut Canvas) {
    c.draw_rect(
        Rect::from_ltrb(-50_000.0, 100.5, 100_000.0, 50_000.0),
        &Paint::fill(GREEN),
    );
    c.concat(Affine::rotate(0.3));
    c.draw_rect(
        Rect::from_ltrb(150.0, -50_000.0, 200.0, 50_000.0),
        &Paint::fill(BLUE),
    );
}

fn grid_10000(c: &mut Canvas) {
    for y in 0..100_u8 {
        for x in 0..100_u8 {
            let rect = Rect::from_xywh(f32::from(x) * 4.0, f32::from(y) * 3.0, 3.0, 2.0);
            let color = Color::from_rgba8(x * 2, y * 2, 160, 255);
            c.draw_rect(rect, &Paint::fill(color));
        }
    }
}

const WHITE: Color = Color::WHITE;

fn stops(stops: &[(f32, Color)]) -> Arc<[Stop]> {
    stops.iter().map(|(o, c)| Stop::new(*o, *c)).collect()
}

fn rrect_radii(c: &mut Canvas) {
    let r = Radius::circular;
    let cases = [
        [r(4.0); 4],
        [r(20.0); 4],
        [r(1000.0); 4], // a pill after shrinking
        [r(0.0), r(10.0), r(20.0), r(30.0)],
        [Radius::new(50.0, 10.0); 4],
        [r(70.0), r(0.0), r(70.0), r(0.0)], // the opposite corners overlap
        [r(0.5); 4],
        [
            Radius::new(60.0, 40.0),
            r(5.0),
            Radius::new(20.0, 40.0),
            r(5.0),
        ],
        [r(1.5); 4],
    ];
    for (i, radii) in cases.into_iter().enumerate() {
        let (column, row) = ((i % 3) as f32, (i / 3) as f32);
        let rect = Rect::from_xywh(20.0 + 125.0 * column, 15.0 + 95.0 * row, 110.0, 80.0);
        let color = [BLUE, RED, GREEN][i % 3];
        c.draw_rrect(&RRect::new(rect, radii), &Paint::fill(color));
    }
}

fn rrect_transformed(c: &mut Canvas) {
    let shape = RRect::new(
        Rect::from_ltrb(-10.0, -10.0, 10.0, 10.0),
        [
            Radius::circular(8.0),
            Radius::circular(3.0),
            Radius::new(10.0, 5.0),
            Radius::ZERO,
        ],
    );
    let transforms = [
        Affine::scale(8.0, 2.0),
        Affine::scale(1.0, 7.0),
        Affine::scale(5.0, 3.0).then(Affine::rotate(0.6)),
        Affine::scale(4.0, 4.0).then(Affine::skew(0.7, 0.0)),
        Affine::skew(0.3, 0.9).then(Affine::scale(5.0, 2.0)),
        Affine::scale(-5.0, 4.0).then(Affine::rotate(2.0)),
    ];
    for (i, transform) in transforms.into_iter().enumerate() {
        let (column, row) = ((i % 3) as f32, (i / 3) as f32);
        c.with_save(|c| {
            c.concat(Affine::translate(80.0 + 120.0 * column, 80.0 + 140.0 * row));
            c.concat(transform);
            c.draw_rrect(&shape, &Paint::fill([BLUE, RED, GREEN][i % 3]));
        });
    }
}

fn border(c: &mut Canvas) {
    for (i, width) in [0.5, 1.0, 2.0, 5.0, 12.0, 60.0].into_iter().enumerate() {
        let (column, row) = ((i % 3) as f32, (i / 3) as f32);
        let rect = Rect::from_xywh(20.0 + 125.0 * column, 20.0 + 135.0 * row, 110.0, 115.0);
        let outer = RRect::uniform(rect, 20.0);
        // The widest border leaves no hole at all.
        let inner = RRect::uniform(rect.outset(-width, -width), 20.0 - width);
        c.draw_drrect(&outer, &inner, &Paint::fill(BLUE));
    }
}

/// Sides of different widths, two of them zero, on fractional coordinates.
fn border_uneven(c: &mut Canvas) {
    let outer = RRect::uniform(Rect::from_ltrb(30.3, 30.6, 190.2, 260.7), 40.0);
    let inner = RRect::new(
        Rect::from_ltrb(50.3, 30.6, 190.2, 252.7),
        [
            Radius::new(20.0, 40.0),
            Radius::circular(40.0),
            Radius::new(40.0, 32.0),
            Radius::new(20.0, 32.0),
        ],
    );
    c.draw_drrect(&outer, &inner, &Paint::fill(RED));
    c.concat(Affine::translate(300.0, 150.0));
    c.concat(Affine::rotate(0.4));
    c.concat(Affine::scale(1.0, 1.8));
    c.draw_drrect(
        &RRect::uniform(Rect::from_ltrb(-60.0, -40.0, 60.0, 40.0), 25.0),
        &RRect::uniform(Rect::from_ltrb(-50.0, -36.0, 40.0, 20.0), 12.0),
        &Paint::fill(GREEN).with_alpha(0.7),
    );
}

fn stripes(c: &mut Canvas) {
    for i in 0..40_u8 {
        let color = [BLUE, RED, GREEN, WHITE][usize::from(i % 4)];
        let rect = Rect::from_xywh(f32::from(i) * 10.0, 0.0, 10.0, 300.0);
        c.draw_rect(rect, &Paint::fill(color));
    }
}

fn clip_rect(c: &mut Canvas) {
    c.with_save(|c| {
        c.clip_rect(Rect::from_ltrb(20.0, 20.0, 180.5, 200.0));
        c.clip_rect(Rect::from_ltrb(40.25, 0.0, 300.0, 140.75));
        stripes(c);
    });
    c.with_save(|c| {
        c.concat(Affine::translate(290.0, 150.0));
        c.concat(Affine::rotate(0.5));
        c.clip_rect(Rect::from_ltrb(-60.0, -90.0, 60.0, 90.0));
        c.concat(Affine::translate(-200.0, -150.0));
        stripes(c);
    });
    c.clip_rect(Rect::from_ltrb(20.0, 220.0, 180.0, 280.0));
    c.clip_rect(Rect::from_ltrb(200.0, 220.0, 380.0, 280.0));
    stripes(c); // nothing is left
}

fn clip_rrect_nested(c: &mut Canvas) {
    c.clip_rrect(&RRect::uniform(
        Rect::from_ltrb(20.0, 20.0, 380.0, 280.0),
        50.0,
    ));
    c.draw_rect(Rect::from_ltrb(0.0, 0.0, 400.0, 300.0), &Paint::fill(WHITE));
    c.with_save(|c| {
        c.concat(Affine::translate(200.0, 150.0));
        c.concat(Affine::rotate(0.3));
        c.clip_rrect(&RRect::uniform(
            Rect::from_ltrb(-150.0, -90.0, 150.0, 90.0),
            60.0,
        ));
        c.concat(Affine::scale(1.0, 0.6));
        c.clip_rrect(&RRect::uniform(
            Rect::from_ltrb(-200.0, -120.0, 120.0, 120.0),
            120.0,
        ));
        c.concat(Affine::translate(-200.0, -150.0));
        stripes(c);
    });
    c.draw_rrect(
        &RRect::uniform(Rect::from_ltrb(330.0, 230.0, 420.0, 320.0), 10.0),
        &Paint::fill(BLUE),
    );
}

const RAINBOW: [(f32, Color); 4] = [(0.0, RED), (0.3, GREEN), (0.6, BLUE), (1.0, WHITE)];
const TILES: [TileMode; 4] = [
    TileMode::Clamp,
    TileMode::Repeat,
    TileMode::Mirror,
    TileMode::Decal,
];

fn gradient_linear(c: &mut Canvas) {
    let hard = [(0.0, RED), (0.5, RED), (0.5, BLUE), (1.0, GREEN)];
    for (i, tile) in TILES.into_iter().enumerate() {
        let y = 10.0 + 72.0 * i as f32;
        let gradient = |start, end, colors: &[(f32, Color)]| {
            Paint::new(Shader::LinearGradient {
                start,
                end,
                stops: stops(colors),
                tile,
            })
        };
        let (start, end) = (Point::new(60.3, 0.0), Point::new(130.3, 0.0));
        let left = Rect::from_xywh(10.0, y, 185.0, 62.0);
        c.draw_rect(left, &gradient(start, end, &RAINBOW));
        let (start, end) = (Point::new(250.0, y + 10.1), Point::new(290.0, y + 40.3));
        let right = RRect::uniform(Rect::from_xywh(205.0, y, 185.0, 62.0), 20.0);
        c.draw_rrect(&right, &gradient(start, end, &hard));
    }
}

fn gradient_transparent(c: &mut Canvas) {
    c.draw_rect(Rect::from_ltrb(0.0, 0.0, 400.0, 300.0), &Paint::fill(WHITE));
    for (i, color) in [RED, GREEN, BLUE].into_iter().enumerate() {
        let shader = Shader::LinearGradient {
            start: Point::new(20.0, 0.0),
            end: Point::new(380.0, 0.0),
            stops: stops(&[(0.0, color), (1.0, Color::TRANSPARENT)]),
            tile: TileMode::Clamp,
        };
        let rect = Rect::from_xywh(20.0, 20.0 + 90.0 * i as f32, 360.0, 80.0);
        c.draw_rect(rect, &Paint::new(shader));
    }
}

fn gradient_radial(c: &mut Canvas) {
    for (i, tile) in TILES.into_iter().enumerate() {
        let (column, row) = ((i % 2) as f32, (i / 2) as f32);
        let rect = Rect::from_xywh(10.0 + 195.0 * column, 10.0 + 145.0 * row, 185.0, 135.0);
        let shader = Shader::RadialGradient {
            center: Point::new(rect.left + 80.2, rect.top + 60.1),
            radius: Radius::new(50.0, 30.0),
            stops: stops(&RAINBOW),
            tile,
        };
        c.draw_rect(rect, &Paint::new(shader));
    }
}

fn gradient_conic(c: &mut Canvas) {
    for (i, start_angle) in [0.0, 1.0, -2.0].into_iter().enumerate() {
        let left = 15.0 + 128.0 * i as f32;
        let shader = Shader::ConicGradient {
            center: Point::new(left + 57.2, 150.3),
            start_angle,
            stops: stops(&RAINBOW),
        };
        let shape = RRect::uniform(Rect::from_xywh(left, 90.0, 115.0, 120.0), 57.0);
        c.draw_rrect(&shape, &Paint::new(shader).with_alpha(0.9));
    }
}

/// 8 x 6 pixels with no symmetry, some of them translucent.
pub(crate) fn test_image() -> Image {
    static IMAGE: OnceLock<Image> = OnceLock::new();
    IMAGE
        .get_or_init(|| {
            let mut pixels = Vec::new();
            for y in 0..6_u8 {
                for x in 0..8_u8 {
                    let alpha = if x + y == 5 { 80 } else { 255 };
                    let blue = if (x + y) % 2 == 0 { 220 } else { 40 };
                    pixels.extend([x * 36, y * 50, blue, alpha]);
                }
            }
            Image::from_rgba8(8, 6, pixels, AlphaType::Unpremultiplied).unwrap()
        })
        .clone()
}

fn image_sampling(c: &mut Canvas) {
    let image = test_image();
    let whole = Rect::from_ltrb(0.0, 0.0, 8.0, 6.0);
    let part = Rect::from_ltrb(2.0, 1.0, 5.0, 4.0);
    for (i, sampling) in [Sampling::Nearest, Sampling::Linear]
        .into_iter()
        .enumerate()
    {
        let y = 10.0 + 145.0 * i as f32;
        let paint = Paint::fill(Color::BLACK);
        let mut draw = |src, dst| c.draw_image(&image, src, dst, sampling, &paint);
        draw(whole, Rect::from_xywh(10.0, y, 180.0, 135.0));
        draw(part, Rect::from_xywh(200.5, y + 0.5, 100.0, 100.0));
        // Half size, where pixel centers fall between texels.
        draw(whole, Rect::from_xywh(320.0, y, 4.0, 3.0));
        // Partly outside the image.
        draw(
            Rect::from_ltrb(4.0, 3.0, 12.0, 9.0),
            Rect::from_xywh(320.0, y + 20.0, 60.0, 45.0),
        );
    }
}

fn image_tiled(c: &mut Canvas) {
    for (i, tile_x) in TILES.into_iter().enumerate() {
        for (j, tile_y) in TILES.into_iter().enumerate() {
            let rect = Rect::from_xywh(5.0 + 99.0 * i as f32, 5.0 + 74.0 * j as f32, 93.0, 68.0);
            let shader = Shader::Image {
                image: test_image(),
                source: Rect::from_ltrb(1.0, 1.0, 7.0, 5.0),
                transform: Affine::scale(5.3, 5.3)
                    .then(Affine::translate(rect.left + 20.1, rect.top + 15.2)),
                tile_x,
                tile_y,
                sampling: [Sampling::Nearest, Sampling::Linear][(i + j) % 2],
            };
            c.draw_rect(rect, &Paint::new(shader));
        }
    }
}

fn image_transformed(c: &mut Canvas) {
    let shader = Shader::Image {
        image: test_image(),
        source: Rect::from_ltrb(0.0, 0.0, 8.0, 6.0),
        transform: Affine::scale(6.0, 4.0).then(Affine::rotate(0.3)),
        tile_x: TileMode::Repeat,
        tile_y: TileMode::Mirror,
        sampling: Sampling::Linear,
    };
    c.concat(Affine::translate(200.0, 150.0));
    c.concat(Affine::skew(0.3, -0.1));
    c.draw_rrect(
        &RRect::uniform(Rect::from_ltrb(-140.0, -110.0, 140.0, 110.0), 60.0),
        &Paint::new(shader).with_alpha(0.8),
    );
}

/// What a browser would send for a simple card with a picture.
fn card(c: &mut Canvas) {
    let page = Shader::LinearGradient {
        start: Point::new(0.0, 0.0),
        end: Point::new(400.0, 300.0),
        stops: stops(&[
            (0.0, Color::from_rgba8(0xe0, 0xe7, 0xff, 0xff)),
            (1.0, Color::from_rgba8(0xfa, 0xe8, 0xff, 0xff)),
        ]),
        tile: TileMode::Clamp,
    };
    c.draw_rect(Rect::from_ltrb(0.0, 0.0, 400.0, 300.0), &Paint::new(page));

    let border = RRect::uniform(Rect::from_ltrb(80.0, 40.0, 320.0, 260.0), 16.0);
    let padding = RRect::uniform(Rect::from_ltrb(81.0, 41.0, 319.0, 259.0), 15.0);
    c.draw_rrect(&padding, &Paint::fill(WHITE));
    c.with_save(|c| {
        c.clip_rrect(&padding);
        c.draw_image(
            &test_image(),
            Rect::from_ltrb(0.0, 1.0, 8.0, 5.0),
            Rect::from_ltrb(81.0, 41.0, 319.0, 160.0),
            Sampling::Linear,
            &Paint::fill(Color::BLACK),
        );
    });
    let gray = Color::from_rgba8(0xd4, 0xd4, 0xd8, 0xff);
    c.draw_drrect(&border, &padding, &Paint::fill(gray));

    // Text comes in M4.
    for (y, width, color) in [
        (176.0, 140.0, Color::from_rgba8(0x3f, 0x3f, 0x46, 0xff)),
        (194.0, 196.0, gray),
    ] {
        let line = RRect::uniform(Rect::from_xywh(100.0, y, width, 8.0), 4.0);
        c.draw_rrect(&line, &Paint::fill(color));
    }
    let button = Shader::LinearGradient {
        start: Point::new(0.0, 216.0),
        end: Point::new(0.0, 244.0),
        stops: stops(&[
            (0.0, Color::from_rgba8(0x63, 0x66, 0xf1, 0xff)),
            (1.0, Color::from_rgba8(0x4f, 0x46, 0xe5, 0xff)),
        ]),
        tile: TileMode::Clamp,
    };
    c.draw_rrect(
        &RRect::uniform(Rect::from_xywh(100.0, 216.0, 90.0, 28.0), 14.0),
        &Paint::new(button),
    );
}
