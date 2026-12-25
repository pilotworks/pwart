//! The basics: shapes, gradients, lines, clips and transforms.
//!
//! `cargo run -p pwart --example shapes`

mod common;

use std::f32::consts::PI;

use pwart::{
    Canvas, Cap, Color, FillRule, Join, Paint, PathBuilder, Point, RRect, Rect, Shader, Stroke,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let blue = Color::from_rgba8(0x25, 0x63, 0xeb, 0xff);
    let orange = Color::from_rgba8(0xf5, 0x9e, 0x0b, 0xff);
    let mut canvas = Canvas::new();

    // A card with a gradient. Coordinates of the gradient are those of the shape.
    let card = Rect::from_xywh(20.0, 20.0, 200.0, 120.0);
    let gradient = Shader::linear_gradient(
        Point::new(card.left, card.top),
        Point::new(card.right, card.bottom),
        &[
            (0.0, blue),
            (1.0, Color::from_rgba8(0x93, 0x33, 0xea, 0xff)),
        ],
    );
    canvas.draw_rrect(&RRect::uniform(card, 16.0), &Paint::new(gradient));

    // Everything can be drawn as a line. The line is centered on the edge.
    let line = Stroke::new(6.0)
        .with_dash(&[14.0, 10.0], 0.0)
        .with_cap(Cap::Round);
    let circle = Point::new(310.0, 80.0);
    canvas.draw_circle(circle, 50.0, &Paint::solid(orange).with_stroke(line));

    // A path: lines and curves, filled or not.
    let mut heart = PathBuilder::new();
    heart
        .move_to(Point::new(0.0, 30.0))
        .cubic_to(
            Point::new(-60.0, -10.0),
            Point::new(-30.0, -50.0),
            Point::new(0.0, -20.0),
        )
        .cubic_to(
            Point::new(30.0, -50.0),
            Point::new(60.0, -10.0),
            Point::new(0.0, 30.0),
        )
        .close();
    let heart = heart.finish(FillRule::NonZero);
    let red = Paint::solid(Color::from_rgba8(0xdc, 0x26, 0x26, 0xff));

    // The same path five times, each one turned a little more. `with_save` undoes the
    // transform at the end.
    for i in 0..5_u8 {
        canvas.with_save(|canvas| {
            canvas.translate(60.0 + 70.0 * f32::from(i), 210.0);
            canvas.rotate(f32::from(i) * PI / 10.0);
            canvas.scale(0.7, 0.7);
            canvas.draw_path(&heart, &red);
        });
    }

    // Clips cut off everything outside. Here, stripes inside of a circle.
    canvas.with_save(|canvas| {
        canvas.clip_rrect(&RRect::circle(Point::new(420.0, 160.0), 55.0));
        let stripe = Paint::solid(blue.with_alpha(0.7));
        for i in 0..12_u8 {
            let x = 360.0 + 11.0 * f32::from(i);
            canvas.draw_rect(Rect::from_xywh(x, 100.0, 5.0, 120.0), &stripe);
        }
    });

    // Corners of lines can be pointed, round or cut off.
    for (i, join) in [Join::Miter, Join::Round, Join::Bevel]
        .into_iter()
        .enumerate()
    {
        let x = 60.0 + 130.0 * i as f32;
        let mut corner = PathBuilder::new();
        corner
            .move_to(Point::new(x, 320.0))
            .line_to(Point::new(x + 40.0, 265.0))
            .line_to(Point::new(x + 80.0, 320.0));
        let stroke = Stroke::new(16.0).with_join(join);
        let paint = Paint::solid(Color::BLACK).with_stroke(stroke);
        canvas.draw_path(&corner.finish(FillRule::NonZero), &paint);
    }

    common::save("shapes.png", &canvas.finish(), 500, 350, Color::WHITE)
}
