//! Uses pwart like a program would, only through the public crate.

use pwart::{
    Affine, BoxShadow, Canvas, Color, FillRule, Font, Image, Paint, Path, PathBuilder, PathError,
    PathOp, Picture, Point, Program, RRect, Radius, Rect, Shader, TileMode, raster::render,
    text::FontFace,
};

const RECT: Rect = Rect::from_xywh(10.0, 20.0, 30.0, 40.0);
const BLACK: Paint = Paint::solid(Color::BLACK);

#[test]
fn everything_that_is_kept_can_go_to_other_threads() {
    fn check<T: Send + Sync + Clone>() {}
    check::<Picture>();
    check::<Path>();
    check::<Image>();
    check::<Font>();
    check::<FontFace>();
    check::<Program>();
    check::<Paint>();
}

#[test]
fn rects_have_an_inside_and_a_center() {
    assert!(RECT.contains(Point::new(10.0, 20.0)));
    assert!(
        !RECT.contains(Point::new(40.0, 30.0)),
        "belongs to the neighbor"
    );
    assert!(!RECT.contains(Point::new(f32::NAN, 30.0)));
    assert_eq!(RECT.center(), Point::new(25.0, 40.0));
    assert_eq!(
        RECT.translated(-10.0, 5.0),
        Rect::from_xywh(0.0, 25.0, 30.0, 40.0)
    );
}

#[test]
fn circles_and_ellipses_touch_the_middle_of_each_side() {
    let circle = RRect::circle(Point::new(5.0, 6.0), 2.0);
    assert_eq!(circle.rect, Rect::from_ltrb(3.0, 4.0, 7.0, 8.0));
    assert_eq!(circle.radii, [Radius::circular(2.0); 4]);
    assert_eq!(RRect::ellipse(RECT).radii, [Radius::new(15.0, 20.0); 4]);
    // Nothing to draw, but no trouble either.
    let mut canvas = Canvas::new();
    canvas.draw_circle(Point::new(5.0, 5.0), -3.0, &BLACK);
    let image = render(&canvas.finish(), 10, 10, None);
    assert!(image.pixels().iter().all(|pixel| *pixel == [0; 4]));
}

#[test]
fn short_forms_of_transforms_do_the_same_as_concat() {
    let draw = |f: &dyn Fn(&mut Canvas)| {
        let mut canvas = Canvas::new();
        f(&mut canvas);
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 20.0, 10.0), &BLACK);
        render(&canvas.finish(), 64, 64, Some(Color::WHITE))
    };
    let short = draw(&|canvas| {
        canvas.translate(20.0, 10.0);
        canvas.rotate(0.4);
        canvas.scale(1.5, 2.0);
    });
    let long = draw(&|canvas| {
        canvas.concat(Affine::translate(20.0, 10.0));
        canvas.concat(Affine::rotate(0.4));
        canvas.concat(Affine::scale(1.5, 2.0));
    });
    assert_eq!(short.pixels(), long.pixels());
}

#[test]
fn tile_modes_apply_to_every_shader_that_has_one() {
    let stops = [(0.0, Color::BLACK), (1.0, Color::WHITE)];
    let (a, b) = (Point::new(0.0, 0.0), Point::new(10.0, 0.0));
    let at_25 = |shader: Shader| {
        let mut canvas = Canvas::new();
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 30.0, 1.0), &Paint::new(shader));
        render(&canvas.finish(), 30, 1, None).pixel(25, 0)
    };
    let linear = Shader::linear_gradient(a, b, &stops);
    assert_eq!(at_25(linear.clone()), [255; 4]);
    assert_eq!(
        at_25(linear.clone().with_tile_mode(TileMode::Decal)),
        [0; 4]
    );
    let repeated = at_25(linear.with_tile_mode(TileMode::Repeat))[0];
    assert!((130..150).contains(&repeated), "{repeated}");
    let radial = Shader::radial_gradient(a, Radius::circular(10.0), &stops);
    assert_eq!(at_25(radial.with_tile_mode(TileMode::Decal)), [0; 4]);
    // These have none, and stay as they are.
    let conic = Shader::conic_gradient(a, 0.0, &stops);
    assert_eq!(conic.clone().with_tile_mode(TileMode::Decal), conic);
}

#[test]
fn shadows_can_be_built_step_by_step() {
    let shadow = BoxShadow::new(Point::new(1.0, 2.0), 3.0, Color::BLACK);
    let inset = shadow.with_spread(4.0).into_inset();
    assert!(!shadow.inset && inset.inset);
    assert_eq!((inset.spread, inset.blur_sigma), (4.0, 3.0));
}

#[test]
fn combining_paths_says_what_is_wrong() {
    let good = Path::from_rrect(&RRect::uniform(RECT, 0.0));
    let mut builder = PathBuilder::new();
    builder
        .move_to(Point::new(0.0, 0.0))
        .line_to(Point::new(f32::INFINITY, 0.0));
    let bad = builder.finish(FillRule::NonZero);
    assert_eq!(good.combine(&bad, PathOp::Union), Err(PathError::NotFinite));
}
