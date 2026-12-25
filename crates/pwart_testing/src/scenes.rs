//! Named scenes. Each one is drawn for a `WIDTH` x `HEIGHT` area.

use pwart_core::{Affine, BlendMode, Canvas, Color, Paint, Picture, Rect};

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

pub const ALL: &[Scene] = &[
    Scene {
        name: "rect_basic",
        draw: rect_basic,
    },
    Scene {
        name: "rect_subpixel",
        draw: rect_subpixel,
    },
    Scene {
        name: "rect_rotated_nonuniform_scale",
        draw: rect_rotated_nonuniform_scale,
    },
    Scene {
        name: "rect_skewed",
        draw: rect_skewed,
    },
    Scene {
        name: "overlapping_alpha",
        draw: overlapping_alpha,
    },
    Scene {
        name: "blend_plus",
        draw: blend_plus,
    },
    Scene {
        name: "nested_transforms",
        draw: nested_transforms,
    },
    Scene {
        name: "rect_huge",
        draw: rect_huge,
    },
    Scene {
        name: "grid_10000",
        draw: grid_10000,
    },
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
