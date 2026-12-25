use std::sync::Arc;

use pwart_core::{
    Affine, BlendMode, BoxShadow, Canvas, Cap, Color, ColorStop, DropShadow, FillRule, Filter,
    GlyphRun, Join, LayerPaint, Paint, Path, PathBuilder, Picture, Point, PositionedGlyph, RRect,
    Radius, Rect, Sampling, Shader, Stroke, TileMode,
};

use crate::{
    fonts::{emoji, sans, shape},
    scenes::{large_image, test_image},
};

/// Small deterministic generator (SplitMix64), so failures can be reproduced
/// from the seed alone.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in `min..max`.
    pub fn range(&mut self, min: f32, max: f32) -> f32 {
        let unit = (self.next_u64() >> 40) as f32 / (1_u64 << 24) as f32;
        min + unit * (max - min)
    }

    /// True once every `n` calls on average.
    pub fn one_in(&mut self, n: u64) -> bool {
        self.next_u64().is_multiple_of(n)
    }
}

/// Overlapping shapes with random transforms, clips, paints and nesting.
///
/// Colors never jump inside a shape: no hard stops, no nearest sampling. At a
/// jump, rounding decides which side a pixel falls on, so renderers may differ.
pub fn random_picture(seed: u64, width: f32, height: f32, commands: usize) -> Picture {
    record_random(seed, None, width, height, commands).finish()
}

/// The same as `random_picture`, except for one command. Mostly, but not always, it
/// stays a command that draws something.
pub fn changed_picture(
    seed: u64,
    changed: Option<usize>,
    width: f32,
    height: f32,
    commands: usize,
) -> Picture {
    record_random(seed, changed, width, height, commands).finish()
}

/// The same as `random_picture`, with a rect on top of everything.
pub fn picture_with_rect(
    seed: u64,
    width: f32,
    height: f32,
    commands: usize,
    rect: Rect,
) -> Picture {
    let mut canvas = Canvas::new();
    canvas.with_save(|c| record_into(c, seed, None, width, height, commands));
    canvas.draw_rect(rect, &Paint::solid(Color::BLACK));
    canvas.finish()
}

fn record_random(
    seed: u64,
    changed: Option<usize>,
    width: f32,
    height: f32,
    commands: usize,
) -> Canvas {
    let mut canvas = Canvas::new();
    record_into(&mut canvas, seed, changed, width, height, commands);
    canvas
}

fn record_into(
    canvas: &mut Canvas,
    seed: u64,
    changed: Option<usize>,
    width: f32,
    height: f32,
    commands: usize,
) {
    let mut depth = 0;
    for index in 0..commands {
        // Every command has numbers of its own, so changing one leaves the others alone.
        let salt = if changed == Some(index) { 1 << 40 } else { 0 };
        let mut random = Random::new(seed << 16 ^ index as u64 ^ salt);
        match random.next_u64() % 18 {
            0 => {
                canvas.save();
                depth += 1;
            }
            11 => {
                let bounds = random_rect(&mut random, width, height, 0.4, 0.9);
                let mut layer = LayerPaint::new()
                    .with_alpha(random.range(0.3, 1.0))
                    .with_blend(random_blend(&mut random));
                while random.one_in(3) {
                    layer = layer.with_filter(random_filter(&mut random));
                }
                canvas.save_layer(random.one_in(3).then_some(bounds), &layer);
                depth += 1;
            }
            1 if depth > 0 => {
                canvas.restore();
                depth -= 1;
            }
            // Only inside a save, so transforms and clips do not pile up forever.
            2 if depth > 0 => canvas.concat(random_transform(&mut random, width, height)),
            3 if depth > 0 => {
                let rect = random_rect(&mut random, width, height, 0.4, 0.9);
                match random.next_u64() % 3 {
                    0 => canvas.clip_rect(rect),
                    1 => canvas.clip_rrect(&random_rrect(&mut random, rect)),
                    _ => canvas.clip_path(&path_from(&mut random, width, height)),
                }
            }
            4 | 5 => {
                let rect = random_rect(&mut random, width, height, 0.01, 0.5);
                let shape = random_rrect(&mut random, rect);
                canvas.draw_rrect(&shape, &random_paint(&mut random, width, height));
            }
            6 => {
                let rect = random_rect(&mut random, width, height, 0.1, 0.5);
                let outer = random_rrect(&mut random, rect);
                let [dx, dy] = [0; 2].map(|_| random.range(0.0, 10.0));
                let inner = random_rrect(&mut random, rect.outset(-dx, -dy));
                canvas.draw_drrect(&outer, &inner, &random_paint(&mut random, width, height));
            }
            9 | 10 => {
                let size = random.range(5.0, 40.0);
                let shaped = if random.one_in(4) {
                    shape(emoji(), "✍✍🏽", size)
                } else {
                    let words = ["Tiếng Việt", "ffi AV", "q\u{303}", "Hello, world"];
                    let word = words[(random.next_u64() % 4) as usize];
                    shape(sans(), word, size)
                };
                let x = random.range(-0.1, 0.9) * width;
                let y = random.range(0.0, 1.1) * height;
                let paint = random_paint(&mut random, width, height);
                canvas.draw_glyphs(&shaped.run, Point::new(x, y), &paint);
            }
            7 | 8 => {
                let path = path_from(&mut random, width, height);
                canvas.draw_path(&path, &random_paint(&mut random, width, height));
            }
            16 => {
                let rect = random_rect(&mut random, width, height, 0.05, 0.5);
                let shape = random_rrect(&mut random, rect);
                let shadow = BoxShadow {
                    offset: Point::new(random.range(-15.0, 15.0), random.range(-15.0, 15.0)),
                    blur_sigma: random.range(-2.0, 12.0),
                    spread: random.range(-8.0, 8.0),
                    color: random_color(&mut random),
                    inset: random.one_in(2),
                };
                canvas.draw_box_shadow(&shape, &shadow);
            }
            17 => {
                let rect = random_rect(&mut random, width, height, 0.1, 0.5);
                let shape = random_rrect(&mut random, rect);
                canvas.filter_backdrop(&shape, &[random_filter(&mut random)]);
            }
            _ => {
                let rect = random_rect(&mut random, width, height, 0.01, 0.3);
                canvas.draw_rect(rect, &random_paint(&mut random, width, height));
            }
        }
    }
}

/// Up to three contours of lines and curves that cross each other freely.
pub fn random_path(seed: u64, width: f32, height: f32) -> Path {
    path_from(&mut Random::new(seed), width, height)
}

fn path_from(random: &mut Random, width: f32, height: f32) -> Path {
    let mut builder = PathBuilder::new();
    for _ in 0..1 + random.next_u64() % 3 {
        let mut point = || {
            // A little outside, too.
            let x = random.range(-0.1, 1.1) * width;
            let y = random.range(-0.1, 1.1) * height;
            Point::new(x, y)
        };
        let points = [0; 16].map(|_| point());
        builder.move_to(points[0]);
        for p in points[1..]
            .as_chunks::<3>()
            .0
            .iter()
            .take(2 + (random.next_u64() % 4) as usize)
        {
            match random.next_u64() % 3 {
                0 => builder.line_to(p[0]),
                1 => builder.quad_to(p[0], p[1]),
                _ => builder.cubic_to(p[0], p[1], p[2]),
            };
        }
        if random.one_in(2) {
            builder.close();
        }
    }
    let rule = if random.one_in(2) {
        FillRule::NonZero
    } else {
        FillRule::EvenOdd
    };
    builder.finish(rule)
}

/// `min` and `max` limit the size, relative to the whole area.
fn random_rect(random: &mut Random, width: f32, height: f32, min: f32, max: f32) -> Rect {
    Rect::from_xywh(
        random.range(-0.1, 0.9) * width,
        random.range(-0.1, 0.9) * height,
        random.range(min, max) * width,
        random.range(min, max) * height,
    )
}

fn random_rrect(random: &mut Random, rect: Rect) -> RRect {
    let largest = random.range(1.0, 60.0);
    let radii = [0; 4].map(|_| match random.next_u64() % 3 {
        0 => Radius::ZERO,
        1 => Radius::circular(random.range(0.0, largest)),
        _ => Radius::new(random.range(0.0, largest), random.range(0.0, largest)),
    });
    RRect::new(rect, radii)
}

fn random_color(random: &mut Random) -> Color {
    let [r, g, b] = [0; 3].map(|_| random.range(0.0, 1.0));
    let alpha = if random.one_in(2) {
        1.0
    } else {
        random.range(0.0, 1.0)
    };
    Color::new(r, g, b, alpha)
}

fn random_paint(random: &mut Random, width: f32, height: f32) -> Paint {
    let center = Point::new(random.range(0.0, width), random.range(0.0, height));
    let tile = [TileMode::Clamp, TileMode::Mirror][(random.next_u64() % 2) as usize];
    let [first, second, third] = [0; 3].map(|_| random_color(random));
    let middle = random.range(0.2, 0.8);
    let stops = |last| -> Arc<[ColorStop]> {
        [(0.0, first), (middle, second), (1.0, last)]
            .map(|(offset, color)| ColorStop::new(offset, color))
            .into()
    };
    let shader = match random.next_u64() % 10 {
        0 => Shader::LinearGradient {
            start: center,
            end: Point::new(center.x + random.range(10.0, 80.0), center.y - 20.0),
            stops: stops(third),
            tile,
        },
        1 => Shader::RadialGradient {
            center,
            radius: Radius::new(random.range(10.0, 80.0), random.range(10.0, 80.0)),
            stops: stops(third),
            tile,
        },
        2 => Shader::ConicGradient {
            center,
            start_angle: random.range(-4.0, 4.0),
            // Ends where it began, so there is no jump after a full turn.
            stops: stops(first),
        },
        3 | 4 => {
            let modes = [
                TileMode::Clamp,
                TileMode::Repeat,
                TileMode::Mirror,
                TileMode::Decal,
            ];
            let mut mode = || modes[(random.next_u64() % 4) as usize];
            let (tile_x, tile_y) = (mode(), mode());
            let (image, scale) = if random.one_in(3) {
                (large_image(), 0.1)
            } else {
                (test_image(), 1.0)
            };
            Shader::Image {
                source: Rect::from_ltrb(0.0, 0.0, image.width() as f32, image.height() as f32),
                image,
                transform: Affine::scale(random.range(1.0, 12.0), random.range(1.0, 12.0))
                    .then(Affine::scale(scale, scale))
                    .then(Affine::rotate(random.range(-3.0, 3.0)))
                    .then(Affine::translate(center.x, center.y)),
                tile_x,
                tile_y,
                sampling: Sampling::Linear,
            }
        }
        _ => Shader::Solid(first),
    };
    let blend = random_blend(random);
    let paint = Paint::new(shader).with_blend(blend);
    if random.one_in(4) {
        paint.with_stroke(random_stroke(random))
    } else {
        paint
    }
}

fn random_stroke(random: &mut Random) -> Stroke {
    let join = [Join::Miter, Join::Round, Join::Bevel][(random.next_u64() % 3) as usize];
    let cap = [Cap::Butt, Cap::Round, Cap::Square][(random.next_u64() % 3) as usize];
    let mut stroke = Stroke::new(random.range(0.3, 12.0))
        .with_join(join)
        .with_cap(cap);
    stroke.fills = random.one_in(4);
    if random.one_in(3) {
        let lengths = [0; 3].map(|_| random.range(0.0, 20.0));
        stroke.with_dash(&lengths, random.range(-20.0, 20.0))
    } else {
        stroke
    }
}

/// Mostly the usual mode. Leaves out modes that magnify the rounding errors of
/// what is already drawn: a backdrop that differs by 1 could then differ by any
/// amount.
fn random_blend(random: &mut Random) -> BlendMode {
    const STABLE: [BlendMode; 20] = [
        BlendMode::Clear,
        BlendMode::Src,
        BlendMode::DstOver,
        BlendMode::SrcIn,
        BlendMode::DstIn,
        BlendMode::SrcOut,
        BlendMode::DstOut,
        BlendMode::SrcAtop,
        BlendMode::DstAtop,
        BlendMode::Xor,
        BlendMode::Plus,
        BlendMode::Plus,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::HardLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
    ];
    if random.one_in(3) {
        STABLE[(random.next_u64() % 20) as usize]
    } else {
        BlendMode::SrcOver
    }
}

/// None of them makes small differences between colors much larger.
fn random_filter(random: &mut Random) -> Filter {
    match random.next_u64() % 8 {
        0..3 => Filter::Blur(random.range(0.0, 14.0)),
        3 | 4 => Filter::DropShadow(DropShadow {
            offset: Point::new(random.range(-20.0, 20.0), random.range(-20.0, 20.0)),
            blur_sigma: random.range(-2.0, 10.0),
            color: random_color(random),
        }),
        5 => Filter::grayscale(random.range(0.0, 1.0)),
        6 => Filter::invert(random.range(0.0, 1.0)),
        _ => Filter::hue_rotate(random.range(-3.0, 3.0)),
    }
}

/// Commands full of NaN, infinities, huge and degenerate values. Drawing them
/// must not panic; what they look like does not matter.
pub fn strange_picture(seed: u64) -> Picture {
    const VALUES: [f32; 9] = [
        0.0,
        -1.0,
        1.0,
        1e-30,
        1e20,
        f32::MAX,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ];
    let mut random = Random::new(seed);
    // Mostly finite, because a single NaN makes a whole path invisible.
    let mut pick = || {
        let count = if random.one_in(8) { 9 } else { 6 };
        VALUES[(random.next_u64() % count) as usize]
    };
    let full = Rect::from_ltrb(0.0, 0.0, 32.0, 32.0);
    let black = Paint::solid(Color::BLACK);
    let mut canvas = Canvas::new();
    for round in 0..3 {
        let color = Color::new(pick(), pick(), pick(), pick());
        let rect = Rect::from_ltrb(pick(), pick(), pick(), pick());
        let radii = [0; 4].map(|_| Radius::new(pick(), pick()));
        let rrect = RRect::new(rect, radii);
        let transform = Affine::new(pick(), pick(), pick(), pick(), pick(), pick());
        let gradient = Shader::RadialGradient {
            center: Point::new(pick(), pick()),
            radius: radii[0],
            stops: [
                ColorStop::new(pick(), color),
                ColorStop::new(pick(), Color::WHITE),
            ]
            .into(),
            tile: TileMode::Mirror,
        };
        let pattern = Shader::Image {
            image: test_image(),
            source: rect,
            transform,
            tile_x: TileMode::Repeat,
            tile_y: TileMode::Mirror,
            sampling: Sampling::Linear,
        };
        canvas.draw_rect(full, &Paint::new(gradient).with_alpha(pick()));
        canvas.draw_rect(full, &Paint::new(pattern));
        canvas.draw_rrect(&rrect, &black);
        canvas.draw_drrect(&RRect::uniform(full, 4.0), &rrect, &black);
        canvas.draw_image(&test_image(), rect, full, Sampling::Nearest, &black);
        let mut builder = PathBuilder::new();
        builder
            .move_to(Point::new(pick(), pick()))
            .line_to(Point::new(pick(), pick()))
            .quad_to(Point::new(pick(), pick()), Point::new(pick(), pick()))
            .cubic_to(
                Point::new(pick(), pick()),
                Point::new(pick(), pick()),
                Point::new(8.0, 8.0),
            );
        let path = builder.finish(FillRule::EvenOdd);
        canvas.draw_path(&path, &black);
        let stroke = Stroke::new(pick())
            .with_join([Join::Miter, Join::Round][(seed % 2) as usize])
            .with_cap(Cap::Round)
            .with_miter_limit(pick())
            .with_dash(&[pick(), pick()], pick());
        let line = Paint::solid(Color::BLACK).with_stroke(stroke);
        canvas.draw_path(&path, &line);
        canvas.draw_rrect(&rrect, &line);
        let glyphs = [0, 1, 40, u32::MAX].map(|id| PositionedGlyph {
            id,
            offset: Point::new(pick(), pick()),
        });
        for face in [sans(), emoji()] {
            let run = GlyphRun {
                font: face.font().clone(),
                size: pick(),
                glyphs: glyphs.into(),
            };
            canvas.draw_glyphs(&run, Point::new(pick(), pick()), &black);
        }
        if seed.is_multiple_of(2) {
            canvas.clip_rrect(&rrect);
        } else {
            canvas.clip_path(&path);
        }
        canvas.concat(transform);
        let shadow = BoxShadow {
            offset: Point::new(pick(), pick()),
            blur_sigma: pick(),
            spread: pick(),
            color,
            inset: seed.is_multiple_of(5),
        };
        canvas.draw_box_shadow(&rrect, &shadow);
        canvas.draw_box_shadow(&RRect::uniform(full, 4.0), &shadow);
        let filters = [
            Filter::Blur(pick()),
            Filter::DropShadow(DropShadow {
                offset: Point::new(pick(), 900.0 * pick()),
                blur_sigma: pick(),
                color,
            }),
            Filter::ColorMatrix([0; 20].map(|_| pick())),
            Filter::hue_rotate(pick()),
        ];
        canvas.filter_backdrop(&RRect::uniform(full, 4.0), &filters);
        canvas.filter_backdrop(&rrect, &filters);
        let mut layer = LayerPaint::new()
            .with_alpha(pick())
            .with_blend(BlendMode::ALL[(seed % 28) as usize]);
        // Only one of the layers. If all three had the largest blur, they would need
        // a hundred million pixels, which says nothing about panics.
        if round == 2 && seed.is_multiple_of(10) {
            layer.filters = filters.into();
        }
        canvas.save_layer(seed.is_multiple_of(3).then_some(rect), &layer);
        canvas.draw_rect(full, &black);
    }
    canvas.finish()
}

fn random_transform(random: &mut Random, width: f32, height: f32) -> Affine {
    let around_center = match random.next_u64() % 3 {
        0 => Affine::rotate(random.range(-3.2, 3.2)),
        1 => Affine::scale(random.range(0.3, 1.8), random.range(0.3, 1.8)),
        _ => Affine::skew(random.range(-0.6, 0.6), random.range(-0.6, 0.6)),
    };
    let (x, y) = (width / 2.0, height / 2.0);
    Affine::translate(-x, -y)
        .then(around_center)
        .then(Affine::translate(x, y))
}
