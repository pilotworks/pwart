use std::sync::Arc;

use pwart_core::{
    Affine, BlendMode, Canvas, Color, Paint, Picture, Point, RRect, Radius, Rect, Sampling, Shader,
    Stop, TileMode,
};

use crate::scenes::test_image;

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
    let mut random = Random::new(seed);
    let mut canvas = Canvas::new(Rect::from_ltrb(0.0, 0.0, width, height));
    let mut depth = 0;
    for _ in 0..commands {
        match random.next_u64() % 12 {
            0 => {
                canvas.save();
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
                if random.one_in(2) {
                    canvas.clip_rect(rect);
                } else {
                    canvas.clip_rrect(&random_rrect(&mut random, rect));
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
            _ => {
                let rect = random_rect(&mut random, width, height, 0.01, 0.3);
                canvas.draw_rect(rect, &random_paint(&mut random, width, height));
            }
        }
    }
    canvas.finish()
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
    let stops = |last| -> Arc<[Stop]> {
        [(0.0, first), (middle, second), (1.0, last)]
            .map(|(offset, color)| Stop::new(offset, color))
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
            Shader::Image {
                image: test_image(),
                source: Rect::from_ltrb(0.0, 0.0, 8.0, 6.0),
                transform: Affine::scale(random.range(1.0, 12.0), random.range(1.0, 12.0))
                    .then(Affine::rotate(random.range(-3.0, 3.0)))
                    .then(Affine::translate(center.x, center.y)),
                tile_x,
                tile_y,
                sampling: Sampling::Linear,
            }
        }
        _ => Shader::Solid(first),
    };
    let blend = if random.one_in(4) {
        BlendMode::Plus
    } else {
        BlendMode::SrcOver
    };
    Paint::new(shader).with_blend(blend)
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
    let mut pick = || VALUES[(random.next_u64() % 9) as usize];
    let full = Rect::from_ltrb(0.0, 0.0, 32.0, 32.0);
    let black = Paint::fill(Color::BLACK);
    let mut canvas = Canvas::new(full);
    for _ in 0..3 {
        let color = Color::new(pick(), pick(), pick(), pick());
        let rect = Rect::from_ltrb(pick(), pick(), pick(), pick());
        let radii = [0; 4].map(|_| Radius::new(pick(), pick()));
        let rrect = RRect::new(rect, radii);
        let transform = Affine::new(pick(), pick(), pick(), pick(), pick(), pick());
        let gradient = Shader::RadialGradient {
            center: Point::new(pick(), pick()),
            radius: radii[0],
            stops: [Stop::new(pick(), color), Stop::new(pick(), Color::WHITE)].into(),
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
        canvas.clip_rrect(&rrect);
        canvas.concat(transform);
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
