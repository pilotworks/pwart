use pwart_core::{Affine, BlendMode, Canvas, Color, Paint, Picture, Rect};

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

/// Overlapping rects with random transforms, colors, blend modes and nesting.
pub fn random_picture(seed: u64, width: f32, height: f32, commands: usize) -> Picture {
    let mut random = Random::new(seed);
    let mut canvas = Canvas::new(Rect::from_ltrb(0.0, 0.0, width, height));
    let mut depth = 0;
    for _ in 0..commands {
        match random.next_u64() % 8 {
            0 => {
                canvas.save();
                depth += 1;
            }
            1 if depth > 0 => {
                canvas.restore();
                depth -= 1;
            }
            // Only inside a save, so transforms do not pile up forever.
            2 if depth > 0 => canvas.concat(random_transform(&mut random, width, height)),
            _ => {
                let rect = Rect::from_xywh(
                    random.range(-0.1, 0.9) * width,
                    random.range(-0.1, 0.9) * height,
                    random.range(0.01, 0.3) * width,
                    random.range(0.01, 0.3) * height,
                );
                let color = Color::new(
                    random.range(0.0, 1.0),
                    random.range(0.0, 1.0),
                    random.range(0.0, 1.0),
                    if random.one_in(2) {
                        1.0
                    } else {
                        random.range(0.0, 1.0)
                    },
                );
                let blend = if random.one_in(4) {
                    BlendMode::Plus
                } else {
                    BlendMode::SrcOver
                };
                canvas.draw_rect(rect, &Paint::fill(color).with_blend(blend));
            }
        }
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
