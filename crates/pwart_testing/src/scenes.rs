//! Named scenes. Each one is drawn for a `WIDTH` x `HEIGHT` area.

use std::sync::{Arc, OnceLock};

use pwart_core::{
    Affine, AlphaType, BlendMode, BoxShadow, Canvas, Cap, Color, ColorSpace, ColorStop, DropShadow,
    FillRule, Filter, Image, Join, LayerPaint, Matrix4, Paint, Path, PathBuilder, PathOp, Picture,
    Point, Program, RRect, Radius, Rect, Sampling, Shader, Stroke, TileMode,
};

pub const WIDTH: u32 = 400;
pub const HEIGHT: u32 = 300;
pub const BACKGROUND: Color = Color::new(0.95, 0.95, 0.97, 1.0);

use crate::{
    Tolerance,
    fonts::{color, emoji, sans, shape, variable},
};
use pwart_text::FontFace;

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
    gradient_two_circles,
    image_sampling,
    image_tiled,
    image_transformed,
    image_shrunk,
    card,
    path_fill_rules,
    path_curves,
    path_transformed,
    path_huge,
    clip_path,
    border_colors,
    image_large,
    text_sizes,
    text_vietnamese,
    text_transformed,
    text_paints,
    text_emoji,
    layer_opacity,
    layer_nested,
    layer_clipped,
    layer_mask,
    blend_porter_duff,
    blend_css,
    blend_groups,
    stroke_joins,
    stroke_curves,
    stroke_dashes,
    stroke_transformed,
    stroke_boxes,
    stroke_text,
    stroke_fill,
    box_shadow,
    box_shadow_transformed,
    filter_blur,
    filter_colors,
    filter_shadows,
    filter_clipped,
    filter_backdrop,
    nested_pictures,
    text_color_font,
    text_variable,
    text_slanted,
    path_ops,
    layer_3d,
    layer_3d_effects,
    programs,
    wide_color,
    chart,
    grid_10000,
];

pub fn find(name: &str) -> Option<&'static Scene> {
    ALL.iter().find(|scene| scene.name == name)
}

impl Scene {
    /// Records the scene with `root` as the outermost transform.
    pub fn picture(&self, root: Affine) -> Picture {
        let mut canvas = Canvas::new();
        canvas.concat(root);
        self.record(&mut canvas);
        canvas.finish()
    }

    /// How far the GPU may be from the CPU renderer. More than usual only with a reason.
    ///
    /// `rounds_early` is for GPUs that round a color to 8 bits before blending it, not only
    /// afterwards. WebGPU allows both. Every blend can then be off by one more.
    pub fn tolerance(&self, rounds_early: bool) -> Tolerance {
        let channel = match (self.name, rounds_early) {
            // `ColorBurn` and `Saturation` divide by values that can be small. At soft
            // edges inside a group, they turn a rounding difference of 1 in the layer
            // into several.
            ("blend_groups", false) => 6,
            ("blend_groups", true) => 12,
            // `saturate(2.5)` turns a rounding difference of 1 in the layer into 3.4.
            ("filter_colors", _) => 4,
            (_, false) => 2,
            (_, true) => 3,
        };
        Tolerance {
            channel,
            outliers: 0,
        }
    }

    /// Records the scene into a canvas that may have other things in it.
    pub fn record(&self, canvas: &mut Canvas) {
        canvas.with_save(self.draw);
    }
}

fn rect_basic(c: &mut Canvas) {
    c.draw_rect(
        Rect::from_xywh(40.0, 40.0, 200.0, 100.0),
        &Paint::solid(BLUE),
    );
    c.draw_rect(
        Rect::from_xywh(180.0, 110.0, 160.0, 140.0),
        &Paint::solid(RED),
    );
}

/// Fractional edges, and lines from a tenth of a pixel up to two pixels.
fn rect_subpixel(c: &mut Canvas) {
    for i in 0..20 {
        let t = i as f32 / 10.0;
        let y = 10.0 + 14.0 * i as f32;
        c.draw_rect(
            Rect::from_xywh(20.0 + t, y + t, 60.0, 8.0),
            &Paint::solid(BLUE),
        );
        c.draw_rect(
            Rect::from_xywh(120.0, y, 240.0, t + 0.1),
            &Paint::solid(RED),
        );
        c.draw_rect(
            Rect::from_xywh(100.3 + 13.0 * i as f32, 0.0, t + 0.1, 300.0),
            &Paint::solid(GREEN).with_alpha(0.6),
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
                &Paint::solid(BLUE).with_alpha(0.7),
            );
        });
    }
}

fn rect_skewed(c: &mut Canvas) {
    c.with_save(|c| {
        c.concat(Affine::skew(0.8, 0.0));
        c.draw_rect(
            Rect::from_xywh(20.0, 30.0, 120.0, 100.0),
            &Paint::solid(GREEN),
        );
    });
    c.concat(Affine::skew(0.3, 1.5));
    c.draw_rect(
        Rect::from_xywh(120.0, -120.0, 60.0, 80.0),
        &Paint::solid(RED),
    );
}

fn overlapping_alpha(c: &mut Canvas) {
    for i in 0..8 {
        let color = [BLUE, RED, GREEN][i % 3];
        let offset = 25.0 * i as f32;
        c.draw_rect(
            Rect::from_xywh(20.0 + offset, 20.0 + offset * 0.8, 160.0, 110.0),
            &Paint::solid(color).with_alpha(0.4),
        );
    }
}

/// Alternating blend modes that overlap, so batches have to be split.
fn blend_plus(c: &mut Canvas) {
    c.draw_rect(
        Rect::from_xywh(20.0, 20.0, 360.0, 260.0),
        &Paint::solid(Color::BLACK),
    );
    for i in 0..9 {
        let color = [BLUE, RED, GREEN][i % 3];
        let blend = [BlendMode::Plus, BlendMode::SrcOver][i % 2];
        let paint = Paint::solid(color).with_alpha(0.6).with_blend(blend);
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
            &Paint::solid(color),
        );
    }
}

/// Much larger than the target, as page backgrounds often are.
fn rect_huge(c: &mut Canvas) {
    c.draw_rect(
        Rect::from_ltrb(-50_000.0, 100.5, 100_000.0, 50_000.0),
        &Paint::solid(GREEN),
    );
    c.concat(Affine::rotate(0.3));
    c.draw_rect(
        Rect::from_ltrb(150.0, -50_000.0, 200.0, 50_000.0),
        &Paint::solid(BLUE),
    );
}

fn grid_10000(c: &mut Canvas) {
    for y in 0..100_u8 {
        for x in 0..100_u8 {
            let rect = Rect::from_xywh(f32::from(x) * 4.0, f32::from(y) * 3.0, 3.0, 2.0);
            let color = Color::from_rgba8(x * 2, y * 2, 160, 255);
            c.draw_rect(rect, &Paint::solid(color));
        }
    }
}

const WHITE: Color = Color::WHITE;

fn stops(stops: &[(f32, Color)]) -> Arc<[ColorStop]> {
    stops.iter().map(|(o, c)| ColorStop::new(*o, *c)).collect()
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
        c.draw_rrect(&RRect::new(rect, radii), &Paint::solid(color));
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
            c.draw_rrect(&shape, &Paint::solid([BLUE, RED, GREEN][i % 3]));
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
        c.draw_drrect(&outer, &inner, &Paint::solid(BLUE));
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
    c.draw_drrect(&outer, &inner, &Paint::solid(RED));
    c.concat(Affine::translate(300.0, 150.0));
    c.concat(Affine::rotate(0.4));
    c.concat(Affine::scale(1.0, 1.8));
    c.draw_drrect(
        &RRect::uniform(Rect::from_ltrb(-60.0, -40.0, 60.0, 40.0), 25.0),
        &RRect::uniform(Rect::from_ltrb(-50.0, -36.0, 40.0, 20.0), 12.0),
        &Paint::solid(GREEN).with_alpha(0.7),
    );
}

fn stripes(c: &mut Canvas) {
    for i in 0..40_u8 {
        let color = [BLUE, RED, GREEN, WHITE][usize::from(i % 4)];
        let rect = Rect::from_xywh(f32::from(i) * 10.0, 0.0, 10.0, 300.0);
        c.draw_rect(rect, &Paint::solid(color));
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
    c.draw_rect(
        Rect::from_ltrb(0.0, 0.0, 400.0, 300.0),
        &Paint::solid(WHITE),
    );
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
        &Paint::solid(BLUE),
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
    c.draw_rect(
        Rect::from_ltrb(0.0, 0.0, 400.0, 300.0),
        &Paint::solid(WHITE),
    );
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

fn gradient_two_circles(c: &mut Canvas) {
    // Start and end: position and radius. A ball with a highlight, a cone, one that begins
    // with nothing, circles that touch, and rings.
    let circles = [
        ([30.3, 25.2, 5.0], [47.1, 45.4, 40.0]),
        ([25.2, 45.1, 8.0], [70.3, 45.2, 20.0]),
        ([20.1, 20.2, -10.0], [60.2, 60.3, 30.0]),
        ([20.2, 45.1, 10.0], [50.2, 45.1, 40.0]),
        ([45.1, 45.2, 10.0], [45.1, 45.2, 30.0]),
    ];
    for (row, tile) in [TileMode::Clamp, TileMode::Mirror, TileMode::Decal]
        .into_iter()
        .enumerate()
    {
        for (column, (start, end)) in circles.into_iter().enumerate() {
            let (x, y) = (8.0 + 78.0 * column as f32, 8.0 + 98.0 * row as f32);
            let shader = Shader::TwoCircleGradient {
                start_center: Point::new(x + start[0] * 0.8, y + start[1]),
                start_radius: start[2],
                end_center: Point::new(x + end[0] * 0.8, y + end[1]),
                end_radius: end[2],
                stops: stops(&RAINBOW),
                tile,
            };
            c.draw_rect(Rect::from_xywh(x, y, 72.0, 90.0), &Paint::new(shader));
        }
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
pub fn test_image() -> Image {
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
        let paint = Paint::solid(Color::BLACK);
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
    c.draw_rrect(&padding, &Paint::solid(WHITE));
    c.with_save(|c| {
        c.clip_rrect(&padding);
        c.draw_image(
            &test_image(),
            Rect::from_ltrb(0.0, 1.0, 8.0, 5.0),
            Rect::from_ltrb(81.0, 41.0, 319.0, 160.0),
            Sampling::Linear,
            &Paint::solid(Color::BLACK),
        );
    });
    let gray = Color::from_rgba8(0xd4, 0xd4, 0xd8, 0xff);
    c.draw_drrect(&border, &padding, &Paint::solid(gray));

    text(
        c,
        100.0,
        184.0,
        18.0,
        "Bãi biển Mỹ Khê",
        Color::from_rgba8(0x18, 0x18, 0x1b, 0xff),
    );
    text(
        c,
        100.0,
        203.0,
        11.0,
        "Cách trung tâm 6 km về phía đông",
        Color::from_rgba8(0x71, 0x71, 0x7a, 0xff),
    );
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
    let label = shape(sans(), "Đặt phòng", 12.0);
    // Centered in the button.
    let x = 145.0 - label.advance / 2.0;
    c.draw_glyphs(&label.run, Point::new(x, 234.0), &Paint::solid(WHITE));
}

/// Five points in one stroke, crossing itself. Radius 1 around the origin.
fn star(rule: FillRule) -> Path {
    let mut builder = PathBuilder::new();
    for i in 0..5_u8 {
        let angle = f32::from(i) * 0.8 * std::f32::consts::PI;
        builder.line_to(Point::new(angle.sin(), -angle.cos()));
    }
    builder.close();
    builder.finish(rule)
}

/// Same path, both rules. Below, nested circles in equal and opposite directions.
fn path_fill_rules(c: &mut Canvas) {
    for (i, rule) in [FillRule::NonZero, FillRule::EvenOdd]
        .into_iter()
        .enumerate()
    {
        let x = 105.0 + 190.0 * i as f32;
        c.with_save(|c| {
            c.concat(Affine::scale(85.0, 85.0).then(Affine::translate(x, 95.0)));
            c.draw_path(&star(rule), &Paint::solid(BLUE));
        });
        for (j, scale) in [1.0, -1.0].into_iter().enumerate() {
            let circle = |r: f32| RRect::uniform(Rect::from_ltrb(-r, -r, r, r), r);
            let mut builder = PathBuilder::new();
            builder.add_rrect(&circle(40.0));
            // Counterclockwise when mirrored.
            let r = 22.0;
            builder.move_to(Point::new(0.0, -r));
            for (x, y) in [(scale, 0.0), (0.0, 1.0), (-scale, 0.0), (0.0, -1.0)] {
                builder.line_to(Point::new(x * r, y * r));
            }
            let path = builder.close().clone().finish(rule);
            c.with_save(|c| {
                c.concat(Affine::translate(x - 45.0 + 90.0 * j as f32, 240.0));
                c.draw_path(&path, &Paint::solid(RED));
            });
        }
    }
}

fn heart() -> Path {
    let p = Point::new;
    let mut builder = PathBuilder::new();
    builder
        .move_to(p(0.0, 30.0))
        .cubic_to(p(-60.0, -10.0), p(-30.0, -50.0), p(0.0, -20.0))
        .cubic_to(p(30.0, -50.0), p(60.0, -10.0), p(0.0, 30.0))
        .close();
    builder.finish(FillRule::NonZero)
}

fn path_curves(c: &mut Canvas) {
    let p = Point::new;
    let colors = Shader::LinearGradient {
        start: p(-40.0, -40.0),
        end: p(40.0, 30.0),
        stops: stops(&RAINBOW),
        tile: TileMode::Clamp,
    };
    c.with_save(|c| {
        c.concat(Affine::scale(2.0, 2.0).then(Affine::translate(105.0, 110.0)));
        c.draw_path(&heart(), &Paint::new(colors));
    });
    // A ring of thin petals, each one only a pixel or two wide at the tips.
    c.with_save(|c| {
        c.concat(Affine::translate(300.0, 105.0));
        for i in 0..12 {
            let mut builder = PathBuilder::new();
            builder
                .move_to(p(15.0, 0.0))
                .quad_to(p(50.0, -14.0), p(95.0, 0.0))
                .quad_to(p(50.0, 14.0), p(15.0, 0.0));
            c.with_save(|c| {
                c.concat(Affine::rotate(i as f32 * std::f32::consts::PI / 6.0));
                let paint = Paint::solid([RED, GREEN][i % 2]).with_alpha(0.8);
                c.draw_path(&builder.finish(FillRule::NonZero), &paint);
            });
        }
    });
    // A cubic with a loop, and one with a cusp.
    let mut builder = PathBuilder::new();
    builder
        .move_to(p(20.0, 280.0))
        .cubic_to(p(240.0, 190.0), p(-20.0, 190.0), p(180.0, 280.0))
        .move_to(p(220.0, 280.0))
        .cubic_to(p(380.0, 200.0), p(220.0, 200.0), p(380.0, 280.0));
    c.draw_path(&builder.finish(FillRule::EvenOdd), &Paint::solid(BLUE));
}

fn path_transformed(c: &mut Canvas) {
    let transforms = [
        Affine::scale(1.6, 0.5),
        Affine::skew(0.8, 0.0),
        Affine::scale(0.2, 0.2),
        Affine::rotate(0.7),
        Affine::scale(-1.2, 1.5).then(Affine::skew(0.0, 0.5)),
        Affine::scale(0.02, 1.0),
    ];
    let shader = Shader::Image {
        image: test_image(),
        source: Rect::from_ltrb(0.0, 0.0, 8.0, 6.0),
        transform: Affine::scale(5.0, 5.0),
        tile_x: TileMode::Repeat,
        tile_y: TileMode::Repeat,
        sampling: Sampling::Linear,
    };
    for (i, transform) in transforms.into_iter().enumerate() {
        let (column, row) = ((i % 3) as f32, (i / 3) as f32);
        c.with_save(|c| {
            c.concat(Affine::translate(75.3 + 125.0 * column, 85.6 + 140.0 * row));
            c.concat(transform);
            c.draw_path(&heart(), &Paint::new(shader.clone()));
        });
    }
}

/// Far larger than the target, so only the visible part may be rasterized.
fn path_huge(c: &mut Canvas) {
    c.with_save(|c| {
        c.concat(Affine::scale(20_000.0, 20_000.0));
        c.concat(Affine::translate(0.01, 0.31));
        c.draw_path(&star(FillRule::EvenOdd), &Paint::solid(GREEN));
    });
    let mut builder = PathBuilder::new();
    let far = 1e6;
    builder
        .move_to(Point::new(-far, 150.0))
        .quad_to(Point::new(200.0, -200.0), Point::new(far, 150.0))
        .line_to(Point::new(200.0, 190.0));
    let paint = Paint::solid(BLUE).with_alpha(0.7);
    c.draw_path(&builder.finish(FillRule::NonZero), &paint);
}

fn clip_path(c: &mut Canvas) {
    c.with_save(|c| {
        c.concat(Affine::translate(110.0, 100.0));
        c.concat(Affine::scale(95.0, 95.0));
        c.clip_path(&star(FillRule::NonZero));
        c.concat(Affine::scale(1.0 / 95.0, 1.0 / 95.0));
        c.concat(Affine::translate(-110.0, -100.0));
        stripes(c);
    });
    // Path, rounded rect and path again, each with its own transform.
    c.concat(Affine::translate(290.0, 170.0));
    c.concat(Affine::rotate(0.2));
    c.with_save(|c| {
        c.concat(Affine::scale(120.0, 120.0));
        c.clip_path(&star(FillRule::EvenOdd));
    });
    c.with_save(|c| {
        c.concat(Affine::scale(3.0, 3.0));
        c.clip_path(&heart());
        c.concat(Affine::scale(1.0 / 3.0, 1.0 / 3.0));
        c.clip_rrect(&RRect::uniform(
            Rect::from_ltrb(-80.0, -80.0, 60.0, 80.0),
            30.0,
        ));
        c.concat(Affine::translate(-200.0, -150.0));
        stripes(c);
    });
}

/// CSS `border` with a different color on every side: the ring is drawn four
/// times, each time clipped to the part between two diagonals. The diagonals go
/// on past the inner corners, or the rounding there would be cut off.
fn border_colors(c: &mut Canvas) {
    let outer = Rect::from_ltrb(60.0, 40.0, 340.0, 260.0);
    let inner = Rect::from_ltrb(90.0, 80.0, 320.0, 250.0);
    let ring = (
        RRect::uniform(outer, 50.0),
        RRect::new(
            inner,
            [
                Radius::new(20.0, 10.0),
                Radius::new(30.0, 10.0),
                Radius::new(30.0, 40.0),
                Radius::new(20.0, 40.0),
            ],
        ),
    );
    let (o, i) = (outer.corners(), inner.corners());
    let diagonal = |corner: usize| {
        let (o, i) = (o[corner], i[corner]);
        Point::new(o.x + (i.x - o.x) * 4.0, o.y + (i.y - o.y) * 4.0)
    };
    let orange = Color::from_rgba8(0xf5, 0x9e, 0x0b, 0xff);
    for (side, color) in [BLUE, RED, GREEN, orange].into_iter().enumerate() {
        let next = (side + 1) % 4;
        let mut builder = PathBuilder::new();
        builder
            .move_to(o[side])
            .line_to(o[next])
            .line_to(diagonal(next))
            .line_to(diagonal(side))
            .close();
        c.with_save(|c| {
            c.clip_path(&builder.finish(FillRule::NonZero));
            c.draw_drrect(&ring.0, &ring.1, &Paint::solid(color));
        });
    }
}

/// 300 x 200 pixels: too large for the atlas, so it gets a texture of its own.
pub(crate) fn large_image() -> Image {
    static IMAGE: OnceLock<Image> = OnceLock::new();
    IMAGE
        .get_or_init(|| {
            let mut pixels = Vec::new();
            for y in 0..200_u32 {
                for x in 0..300_u32 {
                    let ring = ((x * x + y * y) / 700 % 2) as u8;
                    let alpha = if x < 150 { 255 } else { 180 };
                    pixels.extend([
                        (x * 255 / 300) as u8,
                        (y * 255 / 200) as u8,
                        ring * 200,
                        alpha,
                    ]);
                }
            }
            Image::from_rgba8(300, 200, pixels, AlphaType::Unpremultiplied).unwrap()
        })
        .clone()
}

/// Large and small images mixed, so both ways of reading texels are used.
/// A few whole scenes in a grid, some of them twice, and one inside of another. Commands
/// of every kind have to find their data in the merged tables.
fn nested_pictures(c: &mut Canvas) {
    let names = [
        "card",
        "stroke_text",
        "filter_backdrop",
        "clip_path",
        "box_shadow",
        "layer_mask",
        "border",
        "card",
    ];
    let scene = |name| find(name).map(|scene| scene.picture(Affine::IDENTITY));
    let mut grid = Canvas::new();
    for (i, picture) in names.into_iter().filter_map(scene).enumerate() {
        let (column, row) = ((i % 3) as f32, (i / 3) as f32);
        let place =
            Affine::scale(0.3, 0.3).then(Affine::translate(8.0 + 130.0 * column, 5.0 + 98.0 * row));
        grid.with_save(|c| {
            let cell = Rect::from_ltrb(0.0, 0.0, 400.0, 300.0);
            c.clip_rect(place.map_rect_bounds(cell));
            c.draw_picture(&picture, place);
        });
    }
    let grid = grid.finish();
    c.draw_picture(&grid, Affine::IDENTITY);
    // The state of the picture must not stay behind.
    let turned = Affine::scale(0.28, 0.28)
        .then(Affine::rotate(0.2))
        .then(Affine::translate(285.0, 205.0));
    c.draw_picture(&grid, turned);
    c.draw_rect(Rect::from_xywh(0.0, 296.0, 400.0, 4.0), &Paint::solid(RED));
}

/// Thin lines and small dots that must fade to an even gray instead of flickering.
fn image_shrunk(c: &mut Canvas) {
    let image = fine_image();
    let paint = Paint::solid(Color::BLACK);
    let whole = Rect::from_ltrb(0.0, 0.0, 301.0, 200.0);
    let mut x = 10.0;
    for scale in [0.6, 0.4, 0.2, 0.07, 0.01] {
        let place = Rect::from_xywh(x, 10.3, 301.0 * scale, 200.0 * scale);
        c.draw_image(&image, whole, place, Sampling::Linear, &paint);
        x += 301.0 * scale * 0.8 + 6.0;
    }
    // Squeezed along one axis only.
    let place = Rect::from_xywh(10.0, 150.0, 30.0, 130.0);
    c.draw_image(&image, whole, place, Sampling::Linear, &paint);
    // The red frame around this part must not show up.
    let part = Rect::from_ltrb(201.0, 101.0, 260.0, 160.0);
    let place = Rect::from_xywh(60.0, 150.0, 20.0, 20.0);
    c.draw_image(&image, part, place, Sampling::Linear, &paint);
    c.draw_image(
        &image,
        part,
        Rect::from_xywh(60.0, 180.0, 59.0, 59.0),
        Sampling::Linear,
        &paint,
    );
    c.with_save(|c| {
        c.concat(Affine::rotate(0.5).then(Affine::translate(180.0, 150.0)));
        let place = Rect::from_xywh(0.0, 0.0, 90.0, 60.0);
        c.draw_image(&image, whole, place, Sampling::Linear, &paint);
    });
    // Tiles of a size that is not divisible by the factor.
    let tiled = Shader::Image {
        image,
        source: part,
        transform: Affine::scale(0.3, 0.3).then(Affine::translate(280.0, 150.0)),
        tile_x: TileMode::Repeat,
        tile_y: TileMode::Mirror,
        sampling: Sampling::Linear,
    };
    c.draw_rrect(
        &RRect::uniform(Rect::from_xywh(280.0, 150.0, 110.0, 130.0), 10.0),
        &Paint::new(tiled),
    );
}

/// Lines and dots of single pixels, and a red frame with stripes inside.
fn fine_image() -> Image {
    static IMAGE: OnceLock<Image> = OnceLock::new();
    IMAGE
        .get_or_init(|| {
            let mut pixels = Vec::new();
            for y in 0..200_u32 {
                for x in 0..301_u32 {
                    let is_in_frame = (200..261).contains(&x) && (100..161).contains(&y);
                    let is_in_part = (201..260).contains(&x) && (101..160).contains(&y);
                    pixels.extend(if is_in_part {
                        [
                            0,
                            (x - 200) as u8 * 4,
                            if y % 3 == 0 { 255 } else { 0 },
                            255,
                        ]
                    } else if is_in_frame {
                        [255, 0, 0, 255]
                    } else if x < 150 {
                        [if x % 2 == 0 { 255 } else { 0 }; 4]
                    } else if x % 4 == 0 && y % 4 == 0 {
                        [0, 0, 0, 255]
                    } else {
                        [255, 255, 255, 255]
                    });
                }
            }
            Image::from_rgba8(301, 200, pixels, AlphaType::Premultiplied).unwrap()
        })
        .clone()
}

fn image_large(c: &mut Canvas) {
    let paint = Paint::solid(Color::BLACK);
    let (large, small) = (large_image(), test_image());
    let whole = Rect::from_ltrb(0.0, 0.0, 300.0, 200.0);
    c.draw_image(
        &large,
        whole,
        Rect::from_xywh(10.3, 10.6, 250.0, 180.0),
        Sampling::Linear,
        &paint,
    );
    c.draw_image(
        &small,
        Rect::from_ltrb(0.0, 0.0, 8.0, 6.0),
        Rect::from_xywh(200.0, 100.0, 80.0, 60.0),
        Sampling::Linear,
        &paint,
    );
    c.concat(Affine::rotate(0.2));
    c.draw_image(
        &large,
        Rect::from_ltrb(20.0, 30.0, 120.0, 100.0),
        Rect::from_xywh(260.0, 100.0, 120.0, 84.0),
        Sampling::Linear,
        &paint,
    );
}

/// Returns how wide the text is.
fn text(c: &mut Canvas, x: f32, y: f32, size: f32, text: &str, color: Color) -> f32 {
    let shaped = shape(sans(), text, size);
    c.draw_glyphs(&shaped.run, Point::new(x, y), &Paint::solid(color));
    shaped.advance
}

fn text_sizes(c: &mut Canvas) {
    let mut y = 12.0;
    for size in [8.0, 10.0, 12.0, 14.0, 16.0, 20.0, 26.0, 36.0, 60.0] {
        text(
            c,
            10.0,
            y + size * 0.6,
            size,
            "Hamburgefonstiv 0123 AVATAR",
            Color::BLACK,
        );
        y += size * 1.25;
    }
    // Larger than what is snapped to subpixel steps.
    text(c, 240.3, 290.6, 200.0, "ẫ", BLUE);
}

/// Text in single characters, and the same with separate marks.
const VIETNAMESE: [(&str, &str); 3] = [
    (
        "Tiếng Việt: ẫ ợ ỹ",
        "Tie\u{302}\u{301}ng Vie\u{323}\u{302}t: a\u{302}\u{303} o\u{31b}\u{323} y\u{303}",
    ),
    (
        "ẮẰẲẴẶ ẾỀỂỄỆ",
        "A\u{306}\u{301}A\u{306}\u{300}A\u{306}\u{309}A\u{306}\u{303}A\u{323}\u{306} E\u{302}\u{301}E\u{302}\u{300}E\u{302}\u{309}E\u{302}\u{303}E\u{323}\u{302}",
    ),
    (
        "Đường phố Hà Nội",
        "Đu\u{31b}o\u{31b}\u{300}ng pho\u{302}\u{301} Ha\u{300} No\u{323}\u{302}i",
    ),
];

/// Left: single characters. Right: letters followed by separate marks. Both
/// halves must look the same.
fn text_vietnamese(c: &mut Canvas) {
    for (i, (composed, decomposed)) in VIETNAMESE.into_iter().enumerate() {
        let y = 50.0 + 60.0 * i as f32;
        text(c, 10.0, y, 21.0, composed, Color::BLACK);
        text(c, 210.0, y, 21.0, decomposed, Color::BLACK);
    }
    // No single characters exist for these.
    text(
        c,
        10.0,
        250.0,
        44.0,
        "q\u{303} m\u{301} x\u{302}\u{301}",
        RED,
    );
    // Kerning, ligatures and an underline.
    let y = 250.0;
    let width = text(c, 210.0, y, 30.0, "To Ty. ffi", BLUE);
    let metrics = sans().metrics(30.0);
    let line = Rect::from_xywh(
        210.0,
        y + metrics.underline_offset,
        width,
        metrics.underline_thickness,
    );
    c.draw_rect(line, &Paint::solid(BLUE));
}

fn text_transformed(c: &mut Canvas) {
    let word = shape(sans(), "Xoay chữ", 22.0);
    let transforms = [
        Affine::IDENTITY,
        Affine::rotate(std::f32::consts::FRAC_PI_2),
        Affine::rotate(-0.4),
        Affine::skew(-0.4, 0.0),
        Affine::scale(1.4, 0.7),
        Affine::scale(-1.0, 1.0),
    ];
    for (i, transform) in transforms.into_iter().enumerate() {
        let (column, row) = ((i % 3) as f32, (i / 3) as f32);
        c.with_save(|c| {
            c.concat(Affine::translate(70.3 + 130.0 * column, 75.4 + 140.0 * row));
            c.concat(transform);
            let origin = Point::new(-word.advance / 2.0, 6.0);
            c.draw_glyphs(&word.run, origin, &Paint::solid([BLUE, RED, GREEN][i % 3]));
        });
    }
}

fn text_paints(c: &mut Canvas) {
    let big = shape(sans(), "Gradient", 72.0);
    let origin = Point::new(20.0, 80.0);
    let shader = Shader::LinearGradient {
        start: Point::new(20.0, 0.0),
        end: Point::new(20.0 + big.advance, 0.0),
        stops: stops(&RAINBOW[..3]),
        tile: TileMode::Clamp,
    };
    c.draw_glyphs(&big.run, origin, &Paint::new(shader));
    let shader = Shader::Image {
        image: test_image(),
        source: Rect::from_ltrb(0.0, 0.0, 8.0, 6.0),
        transform: Affine::scale(6.0, 6.0),
        tile_x: TileMode::Repeat,
        tile_y: TileMode::Repeat,
        sampling: Sampling::Linear,
    };
    c.draw_glyphs(
        &big.run,
        Point::new(20.0, 160.0),
        &Paint::new(shader).with_alpha(0.8),
    );
    c.draw_rect(
        Rect::from_ltrb(20.0, 185.0, 380.0, 285.0),
        &Paint::solid(Color::BLACK),
    );
    c.with_save(|c| {
        c.clip_rrect(&RRect::uniform(
            Rect::from_ltrb(40.0, 195.0, 360.0, 275.0),
            40.0,
        ));
        c.draw_glyphs(&big.run, Point::new(30.0, 255.0), &Paint::solid(WHITE));
    });
}

fn text_emoji(c: &mut Canvas) {
    let mut x = 10.0;
    for size in [10.0, 16.0, 24.0, 40.0, 64.0, 128.0] {
        // One line of text and emoji on the same baseline.
        let letter = shape(sans(), "Ký", size);
        let sign = shape(emoji(), "✍", size);
        let y = if size < 64.0 { 60.0 } else { 220.0 };
        if size == 64.0 {
            x = 10.0;
        }
        c.draw_glyphs(&letter.run, Point::new(x, y), &Paint::solid(BLUE));
        x += letter.advance;
        c.draw_glyphs(&sign.run, Point::new(x, y), &Paint::solid(Color::BLACK));
        x += sign.advance;
    }
    // Colors do not apply to emoji, but alpha and transforms do.
    c.concat(Affine::translate(60.0, 280.0));
    c.concat(Affine::rotate(-0.3));
    let sign = shape(emoji(), "✍🏽", 50.0);
    c.draw_glyphs(
        &sign.run,
        Point::new(0.0, 0.0),
        &Paint::solid(Color::new(0.9, 0.2, 0.25, 0.5)),
    );
}

/// Three overlapping circles around the origin, about 60 wide.
fn circles(c: &mut Canvas, alpha: f32) {
    for (x, y, color) in [(0.0, -12.0, RED), (-12.0, 8.0, GREEN), (12.0, 8.0, BLUE)] {
        let rect = Rect::from_xywh(x - 18.0, y - 18.0, 36.0, 36.0);
        let circle = RRect::uniform(rect, 18.0);
        c.draw_rrect(&circle, &Paint::solid(color).with_alpha(alpha));
    }
}

/// Left: every shape is translucent, so they show through each other. Right: the
/// group is, as with CSS `opacity`.
fn layer_opacity(c: &mut Canvas) {
    stripes(c);
    for (row, alpha) in [0.3, 0.6, 0.9].into_iter().enumerate() {
        let y = 52.0 + 98.0 * row as f32;
        c.with_save(|c| {
            c.concat(Affine::scale(1.4, 1.4).then(Affine::translate(110.0, y)));
            circles(c, alpha);
        });
        c.with_save(|c| {
            c.concat(Affine::scale(1.4, 1.4).then(Affine::translate(290.0, y)));
            c.with_layer(None, &LayerPaint::new().with_alpha(alpha), |c| {
                circles(c, 1.0)
            });
        });
    }
}

fn layer_nested(c: &mut Canvas) {
    let layer = LayerPaint::new().with_alpha(0.7);
    c.concat(Affine::translate(200.0, 150.0));
    fn nest(c: &mut Canvas, layer: &LayerPaint, depth: usize) {
        c.with_layer(None, layer, |c| {
            let rect = Rect::from_ltrb(-150.0, -100.0, 150.0, 100.0);
            let color = [BLUE, RED, GREEN][depth % 3];
            c.draw_rrect(&RRect::uniform(rect, 30.0), &Paint::solid(color));
            circles(c, 1.0);
            if depth < 5 {
                c.concat(Affine::scale(0.8, 0.8).then(Affine::rotate(0.15)));
                nest(c, layer, depth + 1);
            }
        });
    }
    nest(c, &layer, 0);
}

/// Clips outside, inside and both, with soft edges, and limited bounds.
fn layer_clipped(c: &mut Canvas) {
    let layer = LayerPaint::new().with_alpha(0.75);
    let clip = RRect::uniform(Rect::from_ltrb(-55.3, -40.6, 55.2, 40.7), 25.0);
    for i in 0..6 {
        let (column, row) = ((i % 3) as f32, (i / 3) as f32);
        c.with_save(|c| {
            c.concat(Affine::translate(70.0 + 130.0 * column, 80.0 + 140.0 * row));
            if i & 1 != 0 {
                c.concat(Affine::rotate(0.3));
                c.clip_rrect(&clip);
            }
            let bounds = (i >= 3).then_some(Rect::from_ltrb(-40.0, -60.0, 60.0, 30.0));
            c.with_layer(bounds, &layer, |c| {
                c.with_save(|c| {
                    if i & 2 != 0 {
                        c.clip_rect(Rect::from_ltrb(-30.5, -50.0, 50.0, 50.0));
                    }
                    c.concat(Affine::translate(-200.0, -150.0));
                    stripes(c);
                });
                circles(c, 1.0);
            });
        });
    }
}

/// CSS `mask`: a layer that keeps only what the mask covers.
fn layer_mask(c: &mut Canvas) {
    let mask = LayerPaint::new().with_blend(BlendMode::DstIn);
    let fade = Shader::LinearGradient {
        start: Point::new(20.0, 0.0),
        end: Point::new(380.0, 0.0),
        stops: stops(&[(0.0, Color::BLACK), (1.0, Color::TRANSPARENT)]),
        tile: TileMode::Clamp,
    };
    c.with_layer(None, &LayerPaint::new(), |c| {
        stripes(c);
        c.with_layer(None, &mask, |c| {
            let word = shape(sans(), "Mặt nạ", 110.0);
            c.draw_glyphs(
                &word.run,
                Point::new(15.0, 120.0),
                &Paint::solid(Color::BLACK),
            );
            c.draw_rect(
                Rect::from_ltrb(20.0, 170.0, 380.0, 280.0),
                &Paint::new(fade),
            );
        });
    });
}

/// One tile per mode: a translucent backdrop on the left, a translucent source on
/// top, overlapping in the middle.
fn blend_tiles(c: &mut Canvas, modes: &[BlendMode], columns: usize) {
    let size = 400.0 / columns as f32;
    for (i, mode) in modes.iter().enumerate() {
        let (column, row) = ((i % columns) as f32, (i / columns) as f32);
        c.with_save(|c| {
            c.concat(Affine::translate(column * size, row * 74.0));
            c.with_layer(None, &LayerPaint::new(), |c| {
                let ramp = |from, to, end: Point| {
                    Paint::new(Shader::LinearGradient {
                        start: Point::new(0.0, 0.0),
                        end,
                        stops: stops(&[(0.0, from), (1.0, to)]),
                        tile: TileMode::Clamp,
                    })
                };
                let orange = Color::from_rgba8(0xf5, 0x9e, 0x0b, 0xff);
                let below = ramp(orange, BLUE, Point::new(0.0, 56.0)).with_alpha(0.9);
                let rect = Rect::from_xywh(5.0, 4.0, size - 25.0, 48.0);
                c.draw_rect(rect, &below);
                let top = ramp(GREEN, RED, Point::new(size, 0.0)).with_alpha(0.8);
                let circle = Rect::from_xywh(size - 54.0, 6.3, 48.0, 44.0);
                c.draw_rrect(&RRect::uniform(circle, 22.0), &top.with_blend(*mode));
            });
            text(c, 5.0, 66.0, 8.0, &format!("{mode:?}"), Color::BLACK);
        });
    }
}

fn blend_porter_duff(c: &mut Canvas) {
    blend_tiles(c, &BlendMode::ALL[..13], 4);
}

fn blend_css(c: &mut Canvas) {
    blend_tiles(c, &BlendMode::ALL[13..], 4);
}

/// CSS `mix-blend-mode` on groups, over an opaque page.
fn blend_groups(c: &mut Canvas) {
    let whole = Rect::from_ltrb(0.0, 0.0, 300.0, 200.0);
    c.draw_image(
        &large_image(),
        whole,
        Rect::from_ltrb(0.0, 0.0, 400.0, 300.0),
        Sampling::Linear,
        &Paint::solid(Color::BLACK),
    );
    for (i, mode) in BlendMode::ALL[13..].iter().enumerate() {
        let (column, row) = ((i % 5) as f32, (i / 5) as f32);
        c.with_save(|c| {
            c.concat(Affine::translate(42.0 + 79.0 * column, 52.0 + 98.0 * row));
            c.concat(Affine::rotate(0.2 * i as f32));
            let layer = LayerPaint::new().with_blend(*mode).with_alpha(0.9);
            c.with_layer(None, &layer, |c| circles(c, 1.0));
        });
    }
}

const JOINS: [Join; 3] = [Join::Miter, Join::Round, Join::Bevel];
const CAPS: [Cap; 3] = [Cap::Butt, Cap::Round, Cap::Square];

fn polyline(points: &[(f32, f32)]) -> Path {
    let mut builder = PathBuilder::new();
    for (x, y) in points {
        builder.line_to(Point::new(*x, *y));
    }
    builder.finish(FillRule::NonZero)
}

/// Wide strokes, with the center line on top. Rows: joins and caps. The angles
/// get sharper to the right, until the miter is cut off.
fn stroke_joins(c: &mut Canvas) {
    for (row, (join, cap)) in JOINS.into_iter().zip(CAPS).enumerate() {
        let mut x = 45.0;
        for half_width in [34.0, 24.0, 12.0, 6.0, 0.0] {
            let y = 30.0 + 98.0 * row as f32;
            let path = polyline(&[
                (x - half_width, y + 50.0),
                (x, y),
                (x + half_width, y + 50.0),
            ]);
            let stroke = Stroke::new(17.0).with_join(join).with_cap(cap);
            c.draw_path(
                &path,
                &Paint::solid(BLUE).with_alpha(0.8).with_stroke(stroke),
            );
            c.draw_path(&path, &Paint::solid(WHITE).with_stroke(Stroke::new(1.0)));
            x += half_width + 44.0;
        }
        // Contours without length.
        let stroke = Stroke::new(17.0).with_cap(cap);
        let dot = polyline(&[(375.0, 55.0 + 98.0 * row as f32); 2]);
        c.draw_path(&dot, &Paint::solid(RED).with_stroke(stroke));
    }
}

/// Curves that are hard for strokers: a cusp, a loop, a turn much tighter than
/// the pen, and a curve that goes back on itself.
fn stroke_curves(c: &mut Canvas) {
    let p = Point::new;
    let curves = [
        [p(0.0, 80.0), p(100.0, 0.0), p(0.0, 0.0), p(100.0, 80.0)],
        [
            p(10.0, 80.0),
            p(160.0, -20.0),
            p(-60.0, -20.0),
            p(90.0, 80.0),
        ],
        [p(40.0, 10.0), p(48.0, 110.0), p(52.0, 110.0), p(60.0, 10.0)],
        [p(10.0, 40.0), p(120.0, 40.0), p(120.0, 40.0), p(20.0, 40.0)],
        [p(0.0, 60.0), p(40.0, -40.0), p(60.0, 140.0), p(100.0, 40.0)],
    ];
    for (i, [a, b, d, e]) in curves.into_iter().enumerate() {
        let mut builder = PathBuilder::new();
        builder.move_to(a).cubic_to(b, d, e);
        let path = builder.finish(FillRule::NonZero);
        for (row, width) in [2.0, 22.0].into_iter().enumerate() {
            c.with_save(|c| {
                let x = 12.0 + 78.0 * i as f32;
                c.concat(
                    Affine::scale(0.65, 1.0).then(Affine::translate(x, 30.0 + 140.0 * row as f32)),
                );
                let color = [BLUE, RED, GREEN][i % 3];
                let paint = Paint::solid(color).with_alpha(0.6);
                let stroke = Stroke::new(width).with_cap(CAPS[i % 3]);
                c.draw_path(&path, &paint.with_stroke(stroke));
            });
        }
    }
}

fn stroke_dashes(c: &mut Canvas) {
    let patterns: [&[f32]; 6] = [
        &[12.0, 6.0],
        &[12.0],
        &[20.0, 5.0, 5.0, 5.0],
        &[0.0, 12.0],
        &[1.0, 3.0],
        &[30.0, 10.0, 5.0],
    ];
    for (i, lengths) in patterns.into_iter().enumerate() {
        for (j, cap) in CAPS.into_iter().enumerate() {
            let y = 14.0 + 21.0 * i as f32 + 7.0 * j as f32;
            let stroke = Stroke::new(4.0).with_cap(cap).with_dash(lengths, 0.0);
            let line = polyline(&[(10.0, y), (190.0, y)]);
            c.draw_path(&line, &Paint::solid(BLUE).with_stroke(stroke));
        }
    }
    // Around corners and curves, and across the start of closed contours.
    let stroke = |offset| Stroke::new(8.0).with_dash(&[22.0, 12.0], offset);
    let square = Rect::from_xywh(225.0, 20.0, 150.0, 100.0);
    c.draw_rect(square, &Paint::solid(RED).with_stroke(stroke(11.0)));
    let round = RRect::uniform(Rect::from_xywh(225.0, 160.0, 150.0, 110.0), 45.0);
    let round_caps = Stroke::new(8.0)
        .with_cap(Cap::Round)
        .with_dash(&[0.0, 14.0], 0.0);
    c.draw_rrect(&round, &Paint::solid(GREEN).with_stroke(round_caps));
    c.concat(Affine::scale(85.0, 85.0).then(Affine::translate(100.0, 225.0)));
    let thin = Stroke::new(4.0 / 85.0).with_dash(&[0.2, 0.08], 0.1);
    let paint = Paint::solid(BLUE).with_stroke(thin.with_join(Join::Round));
    c.draw_path(&star(FillRule::NonZero), &paint);
}

/// The pen is distorted together with the path.
fn stroke_transformed(c: &mut Canvas) {
    let transforms = [
        Affine::IDENTITY,
        Affine::scale(1.6, 0.4),
        Affine::skew(0.9, 0.0),
        Affine::scale(-0.4, 1.3).then(Affine::rotate(0.5)),
        Affine::rotate(1.0),
        Affine::scale(0.05, 1.2),
    ];
    for (i, transform) in transforms.into_iter().enumerate() {
        let (column, row) = ((i % 3) as f32, (i / 3) as f32);
        c.with_save(|c| {
            c.concat(Affine::translate(70.3 + 130.0 * column, 80.6 + 140.0 * row));
            c.concat(transform);
            let stroke = Stroke::new(12.0)
                .with_join(JOINS[i % 3])
                .with_cap(Cap::Round);
            c.draw_path(&heart(), &Paint::solid(BLUE).with_stroke(stroke));
            let line = polyline(&[(-30.0, 35.0), (30.0, 35.0)]);
            let stroke = Stroke::new(8.0).with_cap(Cap::Round);
            c.draw_path(&line, &Paint::solid(RED).with_stroke(stroke));
        });
    }
}

/// Boxes that can be drawn as rings, and some that cannot. Columns get wider.
fn stroke_boxes(c: &mut Canvas) {
    let radii = [
        [Radius::ZERO; 4],
        [Radius::circular(12.0); 4],
        [Radius::new(24.0, 10.0); 4],
    ];
    for (row, radii) in radii.into_iter().enumerate() {
        for (column, width) in [0.5, 1.0, 4.0, 14.0, 60.0].into_iter().enumerate() {
            let x = 15.0 + 77.0 * column as f32;
            let rect = Rect::from_xywh(x, 20.0 + 95.0 * row as f32, 55.0, 60.0);
            let join = JOINS[(row + column) % 3];
            let paint = Paint::solid([BLUE, RED, GREEN][row]).with_alpha(0.7);
            let stroke = Stroke::new(width).with_join(join);
            c.draw_rrect(&RRect::new(rect, radii), &paint.with_stroke(stroke));
        }
    }
}

fn stroke_text(c: &mut Canvas) {
    let word = shape(sans(), "Nét chữ", 95.0);
    let colors = Shader::LinearGradient {
        start: Point::new(10.0, 0.0),
        end: Point::new(390.0, 0.0),
        stops: stops(&RAINBOW[..3]),
        tile: TileMode::Clamp,
    };
    let thin = Paint::new(colors).with_stroke(Stroke::new(2.0).with_join(Join::Round));
    c.draw_glyphs(&word.run, Point::new(15.0, 95.0), &thin);
    // An outline around filled text.
    let outline = Stroke::new(9.0).with_join(Join::Round);
    let origin = Point::new(15.0, 190.0);
    c.draw_glyphs(&word.run, origin, &Paint::solid(BLUE).with_stroke(outline));
    c.draw_glyphs(&word.run, origin, &Paint::solid(WHITE));
    let dashes = Stroke::new(3.0).with_dash(&[6.0, 3.0], 0.0);
    c.draw_glyphs(
        &word.run,
        Point::new(15.0, 280.0),
        &Paint::solid(RED).with_stroke(dashes),
    );
}

/// Strokes that cover the inside as well. Text gets bolder from top to bottom.
fn stroke_fill(c: &mut Canvas) {
    let bold = |color: Color, width: f32| {
        let stroke = Stroke::new(width).with_fill();
        Paint::solid(color).with_stroke(stroke)
    };
    let word = shape(sans(), "Chữ đậm dần", 34.0);
    for (row, width) in [0.0, 0.3, 1.0, 2.5].into_iter().enumerate() {
        let origin = Point::new(12.0, 40.0 + 40.0 * row as f32);
        c.draw_glyphs(&word.run, origin, &bold(BLUE, width));
    }
    c.with_save(|c| {
        c.translate(300.0, 95.0);
        c.rotate(-0.4);
        c.scale(1.4, 0.8);
        let origin = Point::new(-70.0, 0.0);
        c.draw_glyphs(&word.run, origin, &bold(RED.with_alpha(0.5), 1.5));
    });
    // A hole that winds the other way, one that does not, and crossing lines.
    let ring = |rule: FillRule, is_reversed: bool| {
        let mut path = PathBuilder::new();
        path.add_rect(Rect::from_ltrb(0.0, 0.0, 70.0, 70.0));
        let mut corners = [(20.0, 20.0), (50.0, 20.0), (50.0, 50.0), (20.0, 50.0)];
        if is_reversed {
            corners.reverse();
        }
        path.move_to(Point::new(corners[0].0, corners[0].1));
        for (x, y) in &corners[1..] {
            path.line_to(Point::new(*x, *y));
        }
        path.close();
        path.finish(rule)
    };
    let star = {
        let mut path = PathBuilder::new();
        for i in 0..5 {
            let (sin, cos) = (i as f32 * 0.8 * std::f32::consts::PI).sin_cos();
            let corner = Point::new(35.0 + 35.0 * sin, 35.0 - 35.0 * cos);
            if i == 0 {
                path.move_to(corner);
            } else {
                path.line_to(corner);
            }
        }
        path.close();
        path.finish(FillRule::EvenOdd)
    };
    let shapes = [
        ring(FillRule::NonZero, true),
        ring(FillRule::EvenOdd, false),
        ring(FillRule::NonZero, false),
        star,
    ];
    for (column, path) in shapes.iter().enumerate() {
        c.with_save(|c| {
            c.translate(20.0 + 95.0 * column as f32, 205.0);
            c.clip_rect(Rect::from_ltrb(-8.0, -8.0, 78.0, 72.0));
            c.draw_path(path, &bold(GREEN.with_alpha(0.6), 8.0));
            c.draw_path(path, &Paint::solid(BLUE));
        });
    }
}

/// Nothing a browser would send: a check that the API suits other uses, too.
fn chart(c: &mut Canvas) {
    let gray = Color::from_rgba8(0x71, 0x71, 0x7a, 0xff);
    let area = Rect::from_ltrb(45.0, 45.0, 385.0, 255.0);
    c.draw_rect(
        Rect::from_ltrb(0.0, 0.0, 400.0, 300.0),
        &Paint::solid(WHITE),
    );
    text(
        c,
        45.0,
        28.0,
        15.0,
        "Lượt truy cập trong tuần",
        Color::BLACK,
    );
    let grid = Stroke::new(1.0).with_dash(&[3.0, 3.0], 0.0);
    for i in 0..=4 {
        let y = area.bottom - area.height() * i as f32 / 4.0;
        let line = polyline(&[(area.left, y + 0.5), (area.right, y + 0.5)]);
        c.draw_path(
            &line,
            &Paint::solid(gray).with_alpha(0.4).with_stroke(grid.clone()),
        );
        let label = shape(sans(), &format!("{}", i * 250), 10.0);
        let origin = Point::new(area.left - 8.0 - label.advance, y + 3.5);
        c.draw_glyphs(&label.run, origin, &Paint::solid(gray));
    }
    let days = ["T2", "T3", "T4", "T5", "T6", "T7", "CN"];
    let points: Vec<Point> = [0.35, 0.5, 0.42, 0.7, 0.62, 0.95, 0.8]
        .into_iter()
        .enumerate()
        .map(|(i, value)| {
            let x = area.left + 20.0 + 50.0 * i as f32;
            Point::new(x, area.bottom - area.height() * value)
        })
        .collect();
    // A smooth line through all points.
    let mut line = PathBuilder::new();
    line.move_to(points[0]);
    for pair in points.windows(2) {
        let middle = (pair[0].x + pair[1].x) / 2.0;
        line.cubic_to(
            Point::new(middle, pair[0].y),
            Point::new(middle, pair[1].y),
            pair[1],
        );
    }
    let mut below = line.clone();
    below
        .line_to(Point::new(points[6].x, area.bottom))
        .line_to(Point::new(points[0].x, area.bottom))
        .close();
    let fade = Shader::LinearGradient {
        start: Point::new(0.0, area.top),
        end: Point::new(0.0, area.bottom),
        stops: stops(&[
            (0.0, Color::new(0.2, 0.4, 1.0, 0.35)),
            (1.0, Color::TRANSPARENT),
        ]),
        tile: TileMode::Clamp,
    };
    c.draw_path(&below.finish(FillRule::NonZero), &Paint::new(fade));
    let stroke = Stroke::new(3.0).with_join(Join::Round).with_cap(Cap::Round);
    c.draw_path(
        &line.finish(FillRule::NonZero),
        &Paint::solid(BLUE).with_stroke(stroke),
    );
    for (point, day) in points.iter().zip(days) {
        let dot = Rect::from_xywh(point.x - 4.5, point.y - 4.5, 9.0, 9.0);
        let dot = RRect::uniform(dot, 4.5);
        c.draw_rrect(&dot, &Paint::solid(WHITE));
        c.draw_rrect(&dot, &Paint::solid(BLUE).with_stroke(Stroke::new(2.0)));
        let label = shape(sans(), day, 11.0);
        let origin = Point::new(point.x - label.advance / 2.0, area.bottom + 18.0);
        c.draw_glyphs(&label.run, origin, &Paint::solid(gray));
    }
}

fn drop(x: f32, y: f32, blur_sigma: f32, spread: f32, alpha: f32) -> BoxShadow {
    BoxShadow {
        offset: Point::new(x, y),
        blur_sigma,
        spread,
        color: Color::new(0.0, 0.0, 0.0, alpha),
        inset: false,
    }
}

/// Shadows as they are common on web pages. The boxes in the middle row are
/// translucent: nothing is drawn below them.
fn box_shadow(c: &mut Canvas) {
    let inset = |shadow| BoxShadow {
        inset: true,
        ..shadow
    };
    let glow = BoxShadow {
        color: BLUE,
        ..drop(0.0, 0.0, 10.0, 4.0, 1.0)
    };
    let shadows: [&[BoxShadow]; 12] = [
        &[drop(0.0, 1.0, 1.5, 0.0, 0.5)],
        &[
            drop(0.0, 10.0, 7.5, -3.0, 0.3),
            drop(0.0, 4.0, 3.0, -4.0, 0.4),
        ],
        &[drop(0.0, 0.0, 0.0, 1.0, 0.8)],
        &[drop(8.0, 8.0, 0.0, 0.0, 0.5)],
        &[drop(0.0, 6.0, 8.0, 0.0, 0.7)],
        &[glow],
        &[drop(-12.0, 12.0, 4.0, -6.0, 0.8)],
        &[drop(0.0, 0.0, 2.0, 12.0, 0.4)],
        &[inset(drop(0.0, 2.0, 3.0, 0.0, 0.6))],
        &[inset(drop(0.0, 0.0, 0.0, 3.0, 0.5))],
        &[inset(drop(10.0, 10.0, 6.0, 0.0, 0.6))],
        &[inset(glow), glow],
    ];
    for (i, shadows) in shadows.into_iter().enumerate() {
        let (column, row) = ((i % 4) as f32, (i / 4) as f32);
        let rect = Rect::from_xywh(20.0 + 96.0 * column, 20.0 + 96.0 * row, 72.0, 64.0);
        let radius = [0.0, 6.0, 16.0, 40.0][i % 4];
        let shape = RRect::uniform(rect, radius);
        // In front to back order, like in CSS.
        for shadow in shadows.iter().rev().filter(|s| !s.inset) {
            c.draw_box_shadow(&shape, shadow);
        }
        let alpha = if row == 1.0 { 0.3 } else { 1.0 };
        c.draw_rrect(&shape, &Paint::solid(WHITE).with_alpha(alpha));
        for shadow in shadows.iter().rev().filter(|s| s.inset) {
            c.draw_box_shadow(&shape, shadow);
        }
    }
}

fn box_shadow_transformed(c: &mut Canvas) {
    let rect = Rect::from_ltrb(-40.0, -30.0, 40.0, 30.0);
    let uneven = RRect::new(
        rect,
        [
            Radius::new(40.0, 15.0),
            Radius::ZERO,
            Radius::circular(25.0),
            Radius::new(10.0, 30.0),
        ],
    );
    let transforms = [
        Affine::rotate(0.4),
        Affine::scale(1.3, 0.6),
        Affine::skew(0.5, 0.0),
        Affine::rotate(2.0).then(Affine::scale(0.8, 1.4)),
        Affine::scale(-1.2, 1.2),
        Affine::skew(0.2, -0.4),
    ];
    for (i, transform) in transforms.into_iter().enumerate() {
        let (column, row) = ((i % 3) as f32, (i / 3) as f32);
        c.with_save(|c| {
            c.concat(Affine::translate(70.0 + 130.0 * column, 80.0 + 140.0 * row));
            if i == 5 {
                let circle = Rect::from_ltrb(-60.0, -60.0, 60.0, 60.0);
                c.clip_rrect(&RRect::uniform(circle, 60.0));
            }
            c.concat(transform);
            c.draw_box_shadow(&uneven, &drop(6.0, 10.0, 6.0, 2.0, 0.7));
            c.draw_rrect(&uneven, &Paint::solid(Color::new(1.0, 0.8, 0.3, 1.0)));
            let inset = BoxShadow {
                inset: true,
                color: RED,
                ..drop(-5.0, 4.0, 4.0, 3.0, 1.0)
            };
            c.draw_box_shadow(&uneven, &inset);
        });
    }
}

/// From a slight blur to one that is done on a much smaller copy.
fn filter_blur(c: &mut Canvas) {
    for (i, sigma) in [0.0, 0.5, 1.5, 4.0, 9.0, 20.0].into_iter().enumerate() {
        let (column, row) = ((i % 3) as f32, (i / 3) as f32);
        let layer = LayerPaint::new().with_filter(Filter::Blur(sigma));
        c.with_save(|c| {
            c.concat(Affine::translate(70.0 + 130.0 * column, 80.0 + 140.0 * row));
            c.with_layer(None, &layer, |c| {
                circles(c, 1.0);
                let word = shape(sans(), "Aĝ", 30.0);
                let origin = Point::new(-word.advance / 2.0, 10.0);
                c.draw_glyphs(&word.run, origin, &Paint::solid(Color::BLACK));
            });
        });
    }
}

/// All color functions of CSS.
fn filter_colors(c: &mut Canvas) {
    stripes(c);
    let filters = [
        Filter::brightness(0.6),
        Filter::brightness(1.5),
        Filter::contrast(0.5),
        Filter::contrast(1.6),
        Filter::grayscale(1.0),
        Filter::sepia(0.9),
        Filter::saturate(2.5),
        Filter::saturate(0.3),
        Filter::hue_rotate(1.6),
        Filter::hue_rotate(-2.4),
        Filter::invert(1.0),
        Filter::opacity(0.5),
    ];
    for (i, filter) in filters.into_iter().enumerate() {
        let (column, row) = ((i % 4) as f32, (i / 4) as f32);
        let area = Rect::from_xywh(8.0 + 98.0 * column, 8.0 + 98.0 * row, 90.0, 88.0);
        let layer = LayerPaint::new().with_filter(filter);
        c.with_layer(None, &layer, |c| {
            let colors = Shader::LinearGradient {
                start: Point::new(area.left, area.top),
                end: Point::new(area.right, area.bottom),
                stops: stops(&RAINBOW),
                tile: TileMode::Clamp,
            };
            c.draw_rrect(&RRect::uniform(area, 12.0), &Paint::new(colors));
            // Translucent, to see that colors are not premultiplied.
            let half = Rect::from_xywh(area.left + 20.0, area.top + 60.0, 65.0, 36.0);
            c.draw_rect(half, &Paint::solid(WHITE).with_alpha(0.5));
        });
    }
}

/// Shadows that follow text, paths and groups.
fn filter_shadows(c: &mut Canvas) {
    let shadow = |x, y, blur_sigma, color| {
        Filter::DropShadow(DropShadow {
            offset: Point::new(x, y),
            blur_sigma,
            color,
        })
    };
    let dark = Color::new(0.0, 0.0, 0.0, 0.6);
    let layer = LayerPaint::new().with_filter(shadow(3.0, 5.0, 3.0, dark));
    c.with_layer(None, &layer, |c| {
        let word = shape(sans(), "Bóng đổ", 60.0);
        c.draw_glyphs(&word.run, Point::new(20.0, 70.0), &Paint::solid(BLUE));
    });
    // One after the other: the second shadow includes the first.
    let twice = LayerPaint::new()
        .with_filter(shadow(8.0, 0.0, 0.0, RED))
        .with_filter(shadow(0.0, 10.5, 0.0, GREEN));
    c.with_layer(None, &twice, |c| {
        let word = shape(sans(), "Hai", 60.0);
        c.draw_glyphs(&word.run, Point::new(285.0, 70.0), &Paint::solid(WHITE));
    });
    for (i, sigma) in [2.0, 12.0].into_iter().enumerate() {
        c.with_save(|c| {
            c.concat(Affine::translate(100.0 + 190.0 * i as f32, 190.0));
            // The offset turns along.
            c.concat(Affine::rotate(0.5 - i as f32));
            let layer = LayerPaint::new().with_filter(shadow(20.0, 20.0, sigma, dark));
            c.with_layer(None, &layer, |c| {
                circles(c, 1.0);
                let ring = Rect::from_ltrb(-60.0, -50.0, 60.0, 50.0);
                let line = Paint::solid(RED).with_stroke(Stroke::new(6.0));
                c.draw_rrect(&RRect::uniform(ring, 20.0), &line);
            });
        });
    }
}

/// Clips and bounds around filters, content outside of the scene, and nesting.
fn filter_clipped(c: &mut Canvas) {
    stripes(c);
    let blur = LayerPaint::new().with_filter(Filter::Blur(6.0));
    // The clip cuts the finished layer: sharp edges, but blurred content.
    c.with_save(|c| {
        c.clip_rrect(&RRect::uniform(
            Rect::from_ltrb(20.0, 20.0, 130.0, 130.0),
            20.0,
        ));
        c.with_layer(None, &blur, |c| {
            c.draw_rect(Rect::from_ltrb(0.0, 0.0, 200.0, 75.0), &Paint::solid(BLUE));
            c.draw_rect(
                Rect::from_ltrb(0.0, 75.0, 200.0, 200.0),
                &Paint::solid(WHITE),
            );
        });
    });
    // The bounds cut the content before it is blurred.
    let bounds = Rect::from_ltrb(160.0, 30.0, 250.0, 120.0);
    c.with_layer(Some(bounds), &blur, |c| {
        c.draw_rect(
            Rect::from_ltrb(100.0, 0.0, 300.0, 200.0),
            &Paint::solid(RED),
        );
    });
    // Mostly outside of the scene, and in the corner.
    c.with_layer(None, &blur, |c| {
        c.draw_rect(
            Rect::from_ltrb(300.0, -80.0, 480.0, -3.0),
            &Paint::solid(GREEN),
        );
        c.draw_rect(
            Rect::from_ltrb(395.0, 40.0, 600.0, 120.0),
            &Paint::solid(BLUE),
        );
    });
    let outer = LayerPaint::new()
        .with_filter(Filter::Blur(1.5))
        .with_filter(Filter::hue_rotate(1.0))
        .with_alpha(0.8);
    c.with_layer(None, &outer, |c| {
        c.concat(Affine::translate(90.0, 220.0));
        c.concat(Affine::scale(1.6, 0.8));
        circles(c, 1.0);
        c.with_layer(None, &blur, |c| {
            c.concat(Affine::translate(70.0, 0.0));
            circles(c, 1.0);
        });
    });
    // A filter that makes something out of nothing, inside of its bounds.
    let bounds = Rect::from_ltrb(290.0, 170.0, 380.0, 280.0);
    let inverted = LayerPaint::new()
        .with_filter(Filter::ColorMatrix([
            1.0, 0.0, 0.0, 0.0, 0.2, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.4, 0.0, 0.0,
            0.0, -1.0, 1.0,
        ]))
        .with_alpha(0.7);
    c.with_layer(Some(bounds), &inverted, |c| {
        let circle = Rect::from_ltrb(310.0, 195.0, 360.0, 245.0);
        c.draw_rrect(&RRect::uniform(circle, 25.0), &Paint::solid(BLUE));
    });
}

/// Frosted glass, as with CSS `backdrop-filter`.
fn filter_backdrop(c: &mut Canvas) {
    stripes(c);
    c.with_save(|c| {
        c.concat(Affine::scale(2.0, 2.0).then(Affine::translate(200.0, 150.0)));
        circles(c, 1.0);
    });
    let glass = Paint::solid(WHITE).with_alpha(0.35);
    let panel = RRect::uniform(Rect::from_ltrb(20.0, 20.0, 190.0, 130.0), 18.0);
    c.filter_backdrop(&panel, &[Filter::Blur(5.0), Filter::saturate(1.8)]);
    c.draw_rrect(&panel, &glass);
    let title = shape(sans(), "Kính mờ", 30.0);
    c.draw_glyphs(
        &title.run,
        Point::new(40.0, 85.0),
        &Paint::solid(Color::BLACK),
    );
    // Overlaps the first one, and sees it.
    let panel = RRect::uniform(Rect::from_ltrb(150.0, 95.0, 260.0, 160.0), 10.0);
    c.filter_backdrop(&panel, &[Filter::invert(1.0)]);
    c.with_save(|c| {
        c.concat(Affine::rotate(-0.3).then(Affine::translate(310.0, 90.0)));
        let panel = RRect::uniform(Rect::from_ltrb(-60.0, -45.0, 60.0, 45.0), 12.0);
        c.filter_backdrop(&panel, &[Filter::Blur(10.0)]);
        c.draw_rrect(&panel, &glass);
    });
    // Only sees what is in the same layer: the blue disk, but not the stripes.
    c.with_layer(None, &LayerPaint::new().with_alpha(0.9), |c| {
        let disk = Rect::from_ltrb(60.0, 180.0, 160.0, 280.0);
        c.draw_rrect(&RRect::uniform(disk, 50.0), &Paint::solid(BLUE));
        let panel = RRect::uniform(Rect::from_ltrb(110.0, 170.0, 240.0, 270.0), 0.0);
        c.filter_backdrop(&panel, &[Filter::Blur(8.0)]);
        c.draw_rrect(&panel, &Paint::solid(RED).with_stroke(Stroke::new(1.0)));
    });
    // Clipped, which must not change what the visible part looks like.
    c.with_save(|c| {
        c.clip_rect(Rect::from_ltrb(280.0, 200.0, 360.0, 300.0));
        let panel = RRect::uniform(Rect::from_ltrb(250.0, 180.0, 390.0, 290.0), 20.0);
        c.filter_backdrop(&panel, &[Filter::Blur(3.0), Filter::grayscale(1.0)]);
    });
}

/// In rows: gradients that repeat or go around, sizes and extend modes, transforms, blend
/// modes, and the color of the text.
const COLOR_GLYPHS: [u32; 40] = [
    0xf0100, 0xf0102, 0xf0200, 0xf0201, 0xf0208, 0xf0210, 0xf0220, 0xf0240, //
    0xf0300, 0xf0302, 0xf0500, 0xf0501, 0xf0502, 0xf0503, 0xf0504, 0xf0505, //
    0xf0600, 0xf0601, 0xf0700, 0xf0702, 0xf0800, 0xf0802, 0xf0900, 0xf0903, //
    0xf0a03, 0xf0a05, 0xf0a07, 0xf0a0b, 0xf0a0c, 0xf0a17, 0xf0a18, 0xf0a1b, //
    0xf0b00, 0xf0b02, 0xf0c01, 0xf0d00, 0xf0e00, 0xf0e01, 0xf1000, 0xf1400,
];

/// All kinds of gradients, transforms and blend modes, in glyphs.
fn text_color_font(c: &mut Canvas) {
    let face = color();
    let ink = Paint::solid(Color::new(0.1, 0.4, 0.2, 1.0));
    let mut glyphs = COLOR_GLYPHS.iter().copied();
    for row in 0..5 {
        for column in 0..8 {
            let Some(code) = glyphs.next() else { return };
            let text: String = char::from_u32(code).into_iter().collect();
            let paint = if row == 4 {
                ink.clone().with_alpha(0.5)
            } else {
                ink.clone()
            };
            // Away from whole pixels: some colors jump along rays, and where a pixel lies
            // exactly on one, GPUs may disagree about the side.
            let origin = Point::new(4.17 + 49.0 * column as f32, 50.29 + 58.0 * row as f32);
            c.draw_glyphs(&shape(face, &text, 46.0).run, origin, &paint);
        }
    }
}

/// Every weight, also outlined.
fn text_variable(c: &mut Canvas) {
    let face = variable();
    let axis = face.axes()[0];
    for step in 0..5 {
        let weight = axis.min + (axis.max - axis.min) * step as f32 / 4.0;
        let face = face.with_variations(&[(axis.tag, weight)]);
        let run = shape(&face, "lijk", 50.0).run;
        let y = 55.0 + 55.0 * step as f32;
        c.draw_glyphs(&run, Point::new(20.0, y), &Paint::solid(Color::BLACK));
        let outline = Paint::solid(Color::BLACK).with_stroke(Stroke::new(1.5));
        c.draw_glyphs(&run, Point::new(210.0, y), &outline);
    }
}

/// Outlines, images and drawings, all slanted. Accents have to stay above their letters,
/// and gradients do not slant.
fn text_slanted(c: &mut Canvas) {
    let slanted = sans().with_slant(FontFace::ITALIC_ANGLE);
    let word = "Nghiêng x\u{302}\u{300}";
    let colors = Shader::LinearGradient {
        start: Point::new(10.0, 0.0),
        end: Point::new(250.0, 0.0),
        stops: stops(&RAINBOW[..3]),
        tile: TileMode::Clamp,
    };
    for (row, face) in [sans(), &slanted].into_iter().enumerate() {
        let run = shape(face, word, 42.0).run;
        let origin = Point::new(12.0, 45.0 + 50.0 * row as f32);
        c.draw_glyphs(&run, origin, &Paint::new(colors.clone()));
    }
    let backwards = shape(&sans().with_slant(-0.5), word, 42.0).run;
    let outline = Paint::solid(BLUE).with_stroke(Stroke::new(1.5));
    c.draw_glyphs(&backwards, Point::new(30.0, 145.0), &outline);
    c.with_save(|c| {
        c.translate(385.0, 15.0);
        c.rotate(std::f32::consts::FRAC_PI_2);
        let run = shape(&slanted, word, 42.0).run;
        c.draw_glyphs(&run, Point::new(0.0, 40.0), &Paint::solid(GREEN));
    });
    let hands = emoji().with_slant(FontFace::ITALIC_ANGLE);
    let run = shape(&hands, "✍✍", 64.0).run;
    c.draw_glyphs(&run, Point::new(15.0, 250.0), &Paint::solid(Color::BLACK));
    let drawings = color().with_slant(FontFace::ITALIC_ANGLE);
    let codes = COLOR_GLYPHS.iter().take(3);
    let word: String = codes.filter_map(|code| char::from_u32(*code)).collect();
    let run = shape(&drawings, &word, 46.0).run;
    // Not on whole pixels, as in `text_color_font`.
    c.draw_glyphs(&run, Point::new(185.17, 250.29), &Paint::solid(RED));
}

/// Two shapes, then what they have in common, and so on. Outlines show the pieces.
fn path_ops(c: &mut Canvas) {
    let mut star = PathBuilder::new();
    for i in 0..5_u8 {
        let angle = f32::from(i) * 0.8 * std::f32::consts::PI;
        let p = Point::new(70.0 + 55.0 * angle.sin(), 70.0 - 55.0 * angle.cos());
        if i == 0 {
            star.move_to(p);
        } else {
            star.line_to(p);
        }
    }
    star.close();
    let star = star.finish(FillRule::NonZero);
    let circle = RRect::uniform(Rect::from_xywh(52.0, 48.0, 70.0, 70.0), 35.0);
    let circle = Path::from_rrect(&circle);
    let results = [
        star.clone(),
        star.simplified().expect("finite"),
        star.combine(&circle, PathOp::Union).expect("finite"),
        star.combine(&circle, PathOp::Intersect).expect("finite"),
        star.combine(&circle, PathOp::Difference).expect("finite"),
        star.combine(&circle, PathOp::Xor).expect("finite"),
    ];
    let fill = Paint::solid(Color::new(0.3, 0.6, 0.9, 1.0));
    let line = Paint::solid(Color::BLACK).with_stroke(Stroke::new(2.0));
    for (i, path) in results.iter().enumerate() {
        c.with_save(|c| {
            c.concat(Affine::translate(
                (i % 3) as f32 * 132.0,
                (i / 3) as f32 * 145.0,
            ));
            c.draw_path(path, &fill);
            c.draw_path(path, &line);
        });
    }
}

const CARD: Rect = Rect::from_ltrb(-55.0, -40.0, 55.0, 40.0);

fn playing_card(c: &mut Canvas) {
    let shape = RRect::uniform(CARD, 8.0);
    c.draw_rrect(&shape, &Paint::solid(Color::new(0.2, 0.35, 0.7, 1.0)));
    let text = shape_text("Việt 3D");
    c.draw_glyphs(&text, Point::new(-44.0, 0.0), &Paint::solid(Color::WHITE));
    for i in 0..6 {
        let line = Rect::from_xywh(-44.0 + 15.0 * i as f32, 12.0, 8.0, 18.0);
        c.draw_rect(line, &Paint::solid(Color::new(1.0, 0.7, 0.2, 1.0)));
    }
}

fn shape_text(text: &str) -> pwart_core::GlyphRun {
    shape(sans(), text, 22.0).run
}

/// Turned around each axis, seen from behind, and almost from the side.
fn layer_3d(c: &mut Canvas) {
    let perspective = Matrix4::perspective(250.0);
    let turns = [
        Matrix4::IDENTITY,
        Matrix4::rotate_y(0.9),
        Matrix4::rotate_x(0.9),
        Matrix4::rotate_z(0.3).then(Matrix4::rotate_y(-0.7)),
        Matrix4::rotate_y(2.6),
        Matrix4::rotate_y(1.5),
        Matrix4::translate(0.0, 0.0, 80.0).then(Matrix4::rotate_x(-0.8)),
        Matrix4::translate(0.0, 0.0, -300.0),
        Matrix4::rotate_x(0.4).then(Matrix4::rotate_y(0.5)),
    ];
    for (i, turn) in turns.into_iter().enumerate() {
        c.with_save(|c| {
            let (x, y) = (67.3 + 132.0 * (i % 3) as f32, 50.2 + 99.0 * (i / 3) as f32);
            c.concat(Affine::translate(x, y));
            c.with_layer_3d(
                CARD,
                &turn.then(perspective),
                &LayerPaint::new(),
                playing_card,
            );
        });
    }
}

/// With clips, filters, blend modes and other layers, inside and outside.
fn layer_3d_effects(c: &mut Canvas) {
    let turn = Matrix4::rotate_y(0.7).then(Matrix4::perspective(250.0));
    let shadow = Filter::DropShadow(DropShadow {
        offset: Point::new(6.0, 8.0),
        blur_sigma: 4.0,
        color: Color::new(0.0, 0.0, 0.0, 0.6),
    });
    let stripes = Rect::from_ltrb(0.0, 30.0, 400.0, 60.0);
    c.draw_rect(stripes, &Paint::solid(Color::new(0.9, 0.5, 0.4, 1.0)));
    let at = |c: &mut Canvas, i: usize, f: &dyn Fn(&mut Canvas)| {
        c.with_save(|c| {
            let (x, y) = (67.0 + 132.0 * (i % 3) as f32, 70.0 + 140.0 * (i / 3) as f32);
            c.concat(Affine::translate(x, y));
            f(c);
        });
    };
    at(c, 0, &|c| {
        let layer = LayerPaint::new().with_filter(shadow.clone());
        c.with_layer_3d(CARD, &turn, &layer, playing_card);
    });
    at(c, 1, &|c| {
        let layer = LayerPaint::new()
            .with_alpha(0.6)
            .with_blend(BlendMode::Multiply);
        c.with_layer_3d(CARD, &turn, &layer, playing_card);
    });
    at(c, 2, &|c| {
        c.clip_rrect(&RRect::uniform(CARD, 40.0));
        c.concat(Affine::scale(1.3, 1.3));
        c.with_layer_3d(CARD, &turn, &LayerPaint::new(), playing_card);
    });
    // One inside of another, which flattens it first.
    at(c, 3, &|c| {
        c.with_layer_3d(CARD, &turn, &LayerPaint::new(), |c| {
            c.draw_rect(CARD, &Paint::solid(Color::new(0.8, 0.9, 0.8, 1.0)));
            let inner = Matrix4::rotate_x(0.9).then(Matrix4::perspective(150.0));
            c.with_layer_3d(CARD, &inner, &LayerPaint::new(), playing_card);
        });
    });
    // Groups, clips and blurs in a layer have nothing to do with the screen.
    at(c, 4, &|c| {
        c.with_layer_3d(CARD, &turn, &LayerPaint::new(), |c| {
            c.clip_rrect(&RRect::uniform(CARD.outset(-4.0, -4.0), 30.0));
            playing_card(c);
            let half = Rect::from_ltrb(0.0, -40.0, 55.0, 40.0);
            c.filter_backdrop(&RRect::uniform(half, 0.0), &[Filter::Blur(2.0)]);
            c.with_layer(None, &LayerPaint::new().with_alpha(0.5), |c| {
                c.draw_rect(CARD.outset(-20.0, -20.0), &Paint::solid(Color::BLACK));
            });
        });
    });
    at(c, 5, &|c| {
        let layer = LayerPaint::new().with_filter(Filter::Blur(3.0));
        c.with_layer_3d(CARD, &turn, &layer, playing_card);
    });
    // Hardly anything in a large layer, right at the edge of what is drawn.
    c.with_save(|c| {
        c.concat(Affine::translate(200.0, 150.0));
        let bounds = Rect::from_ltrb(-190.0, -140.0, 190.0, 140.0);
        c.with_layer_3d(bounds, &turn, &LayerPaint::new(), |c| {
            let bar = Rect::from_xywh(-60.0, -8.0, 90.0, 6.0);
            c.draw_rect(bar, &Paint::solid(Color::new(0.1, 0.5, 0.3, 1.0)));
        });
    });
}

/// The same programs in every picture, so that they are only read once.
fn program(index: usize) -> Program {
    const SOURCES: [&str; 6] = [
        // Ripples around a point.
        "param center: vec2; param time;
         let wave = 0.5 + 0.5 * sin(distance(p, center) * 0.3 - time);
         return vec4(mix(vec3(0.1, 0.2, 0.6), vec3(0.9), wave), 1);",
        // Checkerboard with soft edges.
        "param size;
         let cell = p / size;
         let wave = sin(cell * 3.14159);
         let side = smoothstep(-0.2, 0.2, wave.x * wave.y);
         return vec4(mix(vec3(0.9, 0.4, 0.2), vec3(1, 0.9, 0.7), side), 1);",
        // An image seen through water.
        "param strength;
         let shift = vec2(sin(p.y * 0.2), cos(p.x * 0.15)) * strength;
         return texture((p + shift) / 14);",
        // Angles, conditions and transparency.
        "param center: vec2;
         let d = p - center;
         let turns = (atan2(d.y, d.x) / 6.28318) % 1;
         let r = length(d);
         let is_ring = r > 20 && r < 50;
         let color = clamp(abs((turns * 6 + vec3(0, 4, 2)) % 6 - 3) - 1, 0, 1);
         return vec4(color, select(0.15, 1, is_ring));",
        // A shape from distances.
        "param center: vec2;
         let q = abs(p - center) - vec2(30, 18);
         let outside = max(q, 0);
         let d = length(outside) + min(max(q.x, q.y), 0) - 12;
         let glow = exp(-abs(d) / 6);
         return vec4(0.1, 0.6, 0.5, select(glow, 1, d < 0));",
        // The remaining functions.
        "let a = pow(fract(p.x / 40), 2) + step(60, p.y) * 0.2;
         let b = sqrt(p.y / 130) * (1 - floor(p.x / 66) * 0.4);
         let c = dot(normalize(p + 1), vec2(0.6, 0.8)) * 0.8 + 0.05 * sign(p.x - 50);
         return vec4(a, max(b, 0.1), c + 0.1 * ceil(log(p.y + 1.5) - 3), 1).zyxw;",
    ];
    static PROGRAMS: OnceLock<Vec<Program>> = OnceLock::new();
    let compile = |source: &&str| Program::new(source).unwrap_or_else(|e| panic!("{e}"));
    let programs = PROGRAMS.get_or_init(|| SOURCES.iter().map(compile).collect());
    programs[index].clone()
}

fn programs(c: &mut Canvas) {
    let params: [&[f32]; 6] = [
        &[40.3, 50.2, 1.0],
        &[17.3],
        &[6.0],
        &[60.2, 65.1],
        &[62.0, 65.0],
        &[],
    ];
    let rect = Rect::from_ltrb(0.0, 0.0, 122.0, 130.0);
    for (i, params) in params.into_iter().enumerate() {
        let shader = Shader::Program {
            program: program(i),
            params: params.into(),
            image: (i == 2).then(test_image),
        };
        let paint = Paint::new(shader);
        c.with_save(|c| {
            c.concat(Affine::translate(
                9.0 + 130.0 * (i % 3) as f32,
                10.0 + 145.0 * (i / 3) as f32,
            ));
            match i {
                0 => c.draw_rrect(&RRect::uniform(rect, 30.0), &paint),
                1 => c.draw_rect(rect, &paint.with_blend(BlendMode::Multiply)),
                5 => c.draw_rect(rect, &paint.with_alpha(0.7)),
                _ => c.draw_rect(rect, &paint),
            }
        });
    }
}

/// Colors that most screens cannot show. Here, they look like the closest ones that they
/// can. On a wide target, the difference is larger.
fn wide_color(c: &mut Canvas) {
    let p3 = |r, g, b| Color::from_space(ColorSpace::DisplayP3, r, g, b);
    let pairs = [
        (Color::new(1.0, 0.0, 0.0, 1.0), p3(1.0, 0.0, 0.0)),
        (Color::new(0.0, 1.0, 0.0, 1.0), p3(0.0, 1.0, 0.0)),
        (Color::WHITE, Color::WHITE.brightened(3.0)),
        (
            p3(0.2, 0.7, 0.9),
            Color::from_space(ColorSpace::Rec2020, 0.2, 0.7, 0.9),
        ),
    ];
    for (i, (normal, wide)) in pairs.into_iter().enumerate() {
        let x = 10.0 + 97.0 * i as f32;
        c.draw_rect(Rect::from_xywh(x, 10.0, 87.0, 80.0), &Paint::solid(normal));
        let inner = RRect::uniform(Rect::from_xywh(x + 20.0, 25.0, 47.0, 50.0), 12.0);
        c.draw_rrect(&inner, &Paint::solid(wide).with_alpha(0.9));
    }
    let gradient = Shader::LinearGradient {
        start: Point::new(10.0, 0.0),
        end: Point::new(390.0, 0.0),
        stops: [
            ColorStop::new(0.0, p3(1.0, 0.1, 0.2)),
            ColorStop::new(0.5, Color::WHITE.brightened(4.0)),
            ColorStop::new(1.0, p3(0.0, 0.9, 0.3)),
        ]
        .into(),
        tile: TileMode::Clamp,
    };
    c.draw_rect(
        Rect::from_xywh(10.0, 100.0, 380.0, 40.0),
        &Paint::new(gradient),
    );
    let spaces = [ColorSpace::Srgb, ColorSpace::DisplayP3, ColorSpace::Rec2020];
    for (i, space) in spaces.into_iter().enumerate() {
        let image = test_image().with_color_space(space);
        let source = Rect::from_ltrb(0.0, 0.0, 8.0, 6.0);
        let place = Rect::from_xywh(10.0 + 130.0 * i as f32, 150.0, 120.0, 80.0);
        c.draw_image(
            &image,
            source,
            place,
            Sampling::Linear,
            &Paint::solid(Color::BLACK),
        );
    }
    // Effects have to keep the range.
    let layer = LayerPaint::new()
        .with_filter(Filter::Blur(3.0))
        .with_filter(Filter::saturate(1.2))
        .with_alpha(0.8);
    c.with_layer(None, &layer, |c| {
        let bright = Paint::solid(p3(1.0, 0.5, 0.0).brightened(2.0));
        c.draw_rect(Rect::from_xywh(20.0, 245.0, 160.0, 40.0), &bright);
    });
    let plus = Paint::solid(p3(0.1, 0.3, 0.9)).with_blend(BlendMode::Plus);
    c.draw_rect(Rect::from_xywh(210.0, 240.0, 170.0, 50.0), &plus);
    let multiply = Paint::solid(p3(0.9, 0.6, 0.1)).with_blend(BlendMode::Multiply);
    c.draw_rect(Rect::from_xywh(290.0, 225.0, 60.0, 70.0), &multiply);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scene promises that both columns look the same.
    #[test]
    fn vietnamese_columns_match() {
        for (composed, decomposed) in VIETNAMESE {
            let [a, b] = [composed, decomposed].map(|text| shape(sans(), text, 20.0));
            assert_eq!(a.run, b.run, "{composed}");
        }
    }
}
