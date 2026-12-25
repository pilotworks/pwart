//! Layers and what they are good for: opacity of a group, shadows, blurs, frosted glass and
//! perspective. Also programs, and combining paths.
//!
//! `cargo run -p pwart --example effects`

mod common;

use pwart::{
    BoxShadow, Canvas, Color, Filter, LayerPaint, Matrix4, Paint, Path, PathOp, Point, Program,
    RRect, Rect, Shader,
};

const BLUE: Color = Color::new(0.15, 0.39, 0.92, 1.0);
const PINK: Color = Color::new(0.93, 0.28, 0.6, 1.0);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut canvas = Canvas::new();

    // The shadow of a box needs no layer, and is cheap. Draw it before the box.
    let card = RRect::uniform(Rect::from_xywh(30.0, 30.0, 150.0, 100.0), 14.0);
    let shadow = BoxShadow::new(Point::new(0.0, 6.0), 8.0, Color::BLACK.with_alpha(0.35));
    canvas.draw_box_shadow(&card, &shadow);
    canvas.draw_rrect(&card, &Paint::solid(Color::WHITE));

    // Two circles become transparent as one. Without the layer, one would shine through
    // the other.
    canvas.with_layer(None, &LayerPaint::new().with_alpha(0.5), |canvas| {
        canvas.draw_circle(Point::new(85.0, 80.0), 30.0, &Paint::solid(BLUE));
        canvas.draw_circle(Point::new(120.0, 80.0), 30.0, &Paint::solid(PINK));
    });

    // Frosted glass: first blur what is there, then put a light color on top.
    for i in 0..6_u8 {
        let x = 220.0 + 30.0 * f32::from(i);
        let color = if i % 2 == 0 { BLUE } else { PINK };
        canvas.draw_rect(Rect::from_xywh(x, 30.0, 18.0, 100.0), &Paint::solid(color));
    }
    let glass = RRect::uniform(Rect::from_xywh(240.0, 55.0, 130.0, 50.0), 12.0);
    canvas.filter_backdrop(&glass, &[Filter::Blur(5.0)]);
    canvas.draw_rrect(&glass, &Paint::solid(Color::WHITE.with_alpha(0.5)));

    // A card that turns away from the viewer.
    canvas.with_save(|canvas| {
        canvas.translate(105.0, 210.0);
        let turn = Matrix4::rotate_y(0.8).then(Matrix4::perspective(300.0));
        let bounds = Rect::from_ltrb(-75.0, -50.0, 75.0, 50.0);
        canvas.with_layer_3d(bounds, &turn, &LayerPaint::new(), |canvas| {
            canvas.draw_rrect(&RRect::uniform(bounds, 14.0), &Paint::solid(BLUE));
            canvas.draw_circle(Point::new(0.0, 0.0), 26.0, &Paint::solid(Color::WHITE));
        });
    });

    // A program computes the color of each point. Parameters can change in every frame.
    let ripples = Program::new(
        "param center: vec2;
         param time;
         let wave = 0.5 + 0.5 * sin(distance(p, center) * 0.35 - time);
         return vec4(mix(vec3(0.15, 0.39, 0.92), vec3(1), wave), 1);",
    )?;
    let paint = Paint::new(Shader::program(&ripples, &[265.0, 210.0, 1.0]));
    let area = RRect::uniform(Rect::from_xywh(210.0, 160.0, 110.0, 100.0), 14.0);
    canvas.draw_rrect(&area, &paint);

    // One shape cut out of another. The result is a path like any other.
    let square = Path::from_rrect(&RRect::uniform(
        Rect::from_xywh(345.0, 160.0, 90.0, 90.0),
        14.0,
    ));
    let circle = Path::from_rrect(&RRect::circle(Point::new(435.0, 250.0), 45.0));
    let bitten = square.combine(&circle, PathOp::Difference)?;
    canvas.draw_path(&bitten, &Paint::solid(PINK));

    let background = Color::from_rgba8(0xf3, 0xf4, 0xf6, 0xff);
    common::save("effects.png", &canvas.finish(), 470, 290, background)
}
