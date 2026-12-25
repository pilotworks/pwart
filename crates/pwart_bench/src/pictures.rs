//! What is measured. Every entry makes a function that returns the picture for
//! each frame.

use pwart::{
    Affine, AlphaType, BlendMode, Canvas, Color, FillRule, Filter, Image, LayerPaint, Paint, Path,
    PathBuilder, Picture, Point, RRect, Rect, Sampling, Stroke,
};
use pwart_testing::{fonts, page::Page};

use crate::{Frame, HEIGHT, SCALE, WIDTH};

type Frames = Box<dyn FnMut(usize) -> Frame>;

/// Name, and what makes the frames.
pub type Entry = (&'static str, fn() -> Frames);

/// Cards on the long page. 120 screens or so.
const CARDS: u32 = 1000;

const SCREEN: Rect = Rect::from_ltrb(0.0, 0.0, WIDTH as f32, HEIGHT as f32);

pub const ALL: &[Entry] = &[
    ("page, still", || still(page(18))),
    ("long page, still", || still(page(CARDS))),
    ("long page, scrolling", scrolling),
    ("10,000 rects", || still(rects())),
    ("screen of text", || still(text())),
    ("path that changes, 100 px", || changing_path(50.0)),
    ("path that changes, 250 px", || changing_path(125.0)),
    ("path that changes, 500 px", || changing_path(250.0)),
    ("path that changes, 1000 px", || changing_path(500.0)),
    ("path that changes, 1800 px", || changing_path(900.0)),
    ("stroke that changes, 800 px", changing_stroke),
    ("50 paths that change, 300 px", many_paths),
    ("map that changes, 20,000 edges", changing_map),
    ("clips, 1 deep", || still(clips(1))),
    ("clips, 8 deep", || still(clips(8))),
    ("clips, 32 deep", || still(clips(32))),
    ("clip by path", || still(path_clip())),
    ("blur 3 px, whole screen", || still(blur(3.0))),
    ("blur 4 px, whole screen", || still(blur(4.0))),
    ("blur 8 px, whole screen", || still(blur(8.0))),
    ("blur 32 px, whole screen", || still(blur(32.0))),
    ("blur 256 px, whole screen", || still(blur(256.0))),
    ("glass bar, 20 px", || still(glass())),
    ("100 layers, small", || still(layers(100, 200.0))),
    ("20 layers, whole screen", || still(layers(20, 3000.0))),
    ("100 layers, whole screen", || still(layers(100, 3000.0))),
    ("50 multiply, overlapping", || still(multiply())),
    ("photo 4000 x 3000, small", || still(photo())),
];

/// Pictures that are drawn by means of tiles.
pub const TILED: &[Entry] = &[
    ("tiles: long page, still", || still(page(CARDS))),
    ("tiles: long page, scrolling", tiled_scrolling),
    ("tiles: long page, blinking cursor", blinking),
    ("tiles: long page, all new", all_new),
];

/// Device pixels per frame. At 120 frames per second, two screens per second.
const SCROLL_STEP: f32 = 40.0;

fn tiled_scrolling() -> Frames {
    let picture = page(CARDS);
    Box::new(move |index| Frame {
        picture: picture.clone(),
        scroll: SCROLL_STEP * index as f32,
    })
}

/// Records the whole page again every time. Only the cursor is different.
fn blinking() -> Frames {
    Box::new(|index| {
        frame(
            Page {
                cards: CARDS,
                scale: SCALE,
                cursor: index.is_multiple_of(2),
            }
            .picture(),
        )
    })
}

/// Everything moves by one pixel, so nothing can be kept.
fn all_new() -> Frames {
    Box::new(|index| {
        let page = Page {
            cards: CARDS,
            scale: SCALE,
            cursor: false,
        };
        frame(page.scrolled(index as f32))
    })
}

fn still(picture: Picture) -> Frames {
    Box::new(move |_| frame(picture.clone()))
}

fn frame(picture: Picture) -> Frame {
    Frame {
        picture,
        scroll: 0.0,
    }
}

fn page(cards: u32) -> Picture {
    Page {
        cards,
        scale: SCALE,
        cursor: false,
    }
    .picture()
}

/// Draws a finished picture at another place. Until pictures can contain others,
/// everything is recorded again, before the clock starts.
fn scrolling() -> Frames {
    let page = Page {
        cards: CARDS,
        scale: SCALE,
        cursor: false,
    };
    Box::new(move |index| frame(page.scrolled(SCROLL_STEP * index as f32)))
}

fn record(draw: impl FnOnce(&mut Canvas)) -> Picture {
    let mut canvas = Canvas::new();
    canvas.draw_rect(SCREEN, &Paint::solid(Color::WHITE));
    draw(&mut canvas);
    canvas.finish()
}

fn rects() -> Picture {
    record(|c| {
        for i in 0..10_000 {
            let (x, y) = ((i % 100) as f32 * 30.0, (i / 100) as f32 * 19.0);
            let color = Color::new(x / 3000.0, y / 1900.0, 0.5, 0.8);
            c.draw_rect(Rect::from_xywh(x, y, 40.0, 30.0), &Paint::solid(color));
        }
    })
}

fn text() -> Picture {
    let line = "Sáng sớm là lúc đẹp nhất để ngắm mặt trời mọc, the quick brown fox. ".repeat(4);
    let run = fonts::shape(fonts::sans(), &line, 28.0).run;
    record(|c| {
        for i in 0..50 {
            let origin = Point::new(20.0, 40.0 + 38.0 * i as f32);
            c.draw_glyphs(&run, origin, &Paint::solid(Color::BLACK));
        }
    })
}

fn blob(size: f32, phase: f32) -> Path {
    let mut builder = PathBuilder::new();
    let point = |i: usize, wave: f32| {
        let angle = i as f32 / 40.0 * std::f32::consts::TAU;
        let radius = size * (0.8 + 0.2 * (angle * wave + phase).sin());
        Point::new(1000.0 + radius * angle.cos(), 980.0 + radius * angle.sin())
    };
    builder.move_to(point(0, 5.0));
    for i in 0..20 {
        builder.quad_to(point(2 * i + 1, 7.0), point(2 * i + 2, 5.0));
    }
    builder.close();
    builder.finish(FillRule::NonZero)
}

fn changing_path(radius: f32) -> Frames {
    Box::new(move |index| {
        let path = blob(radius, index as f32 * 0.1);
        frame(record(|c| c.draw_path(&path, &Paint::solid(Color::BLACK))))
    })
}

fn changing_stroke() -> Frames {
    Box::new(|index| {
        let path = blob(400.0, index as f32 * 0.1);
        let paint = Paint::solid(Color::BLACK).with_stroke(Stroke::new(12.0));
        frame(record(|c| c.draw_path(&path, &paint)))
    })
}

/// Like a chart or an illustration that is animated.
fn many_paths() -> Frames {
    Box::new(|index| {
        frame(record(|c| {
            for i in 0..50 {
                let path = blob(150.0, (index + 7 * i) as f32 * 0.1);
                let (x, y) = ((i % 10) as f32 * 280.0, (i / 10) as f32 * 350.0);
                let color = Color::new(i as f32 / 50.0, 0.4, 0.6, 0.8);
                c.with_save(|c| {
                    c.concat(Affine::translate(x - 850.0, y - 800.0));
                    c.draw_path(&path, &Paint::solid(color));
                });
            }
        }))
    })
}

/// Countries with ragged borders, while zooming in.
fn changing_map() -> Frames {
    Box::new(|index| {
        let mut builder = PathBuilder::new();
        for country in 0..40 {
            let (x, y) = ((country % 8) as f32 * 340.0, (country / 8) as f32 * 360.0);
            for i in 0..500 {
                let angle = i as f32 / 500.0 * std::f32::consts::TAU;
                let ragged = (angle * 37.0 + country as f32).sin() * (angle * 91.0).cos();
                let radius = 150.0 + 14.0 * ragged;
                let p = Point::new(
                    170.0 + x + radius * angle.cos(),
                    180.0 + y + radius * angle.sin(),
                );
                if i == 0 {
                    builder.move_to(p);
                } else {
                    builder.line_to(p);
                }
            }
            builder.close();
        }
        let path = builder.finish(FillRule::NonZero);
        let zoom = 1.0 + index as f32 * 0.001;
        frame(record(|c| {
            c.concat(Affine::scale(zoom, zoom));
            c.draw_path(&path, &Paint::solid(Color::BLACK));
        }))
    })
}

fn clips(depth: u32) -> Picture {
    record(|c| {
        for i in 0..depth {
            let inset = i as f32;
            c.clip_rrect(&RRect::uniform(SCREEN.outset(-inset, -inset), 60.0));
        }
        c.draw_rect(SCREEN, &Paint::solid(Color::BLACK));
    })
}

fn path_clip() -> Picture {
    let path = Path::from_rrect(&RRect::uniform(SCREEN, 60.0));
    record(|c| {
        c.clip_path(&path);
        c.draw_rect(SCREEN, &Paint::solid(Color::BLACK));
    })
}

/// Something to look at behind filters.
fn stripes(c: &mut Canvas) {
    for i in 0..30 {
        let rect = Rect::from_xywh(100.0 * i as f32, 0.0, 50.0, HEIGHT as f32);
        c.draw_rect(rect, &Paint::solid(Color::new(0.1, 0.3, 0.8, 1.0)));
    }
}

fn blur(sigma: f32) -> Picture {
    let layer = LayerPaint::new().with_filter(Filter::Blur(sigma));
    record(|c| c.with_layer(None, &layer, stripes))
}

fn glass() -> Picture {
    record(|c| {
        stripes(c);
        let bar = RRect::uniform(Rect::from_ltrb(0.0, 0.0, WIDTH as f32, 128.0), 0.0);
        c.filter_backdrop(&bar, &[Filter::Blur(20.0)]);
    })
}

fn layers(count: u32, size: f32) -> Picture {
    let half = LayerPaint::new().with_alpha(0.5);
    record(|c| {
        for i in 0..count {
            let (x, y) = ((i % 10) as f32 * 290.0, (i / 10) as f32 * 180.0);
            c.with_layer(None, &half, |c| {
                for step in [0.0, 20.0] {
                    let rect = Rect::from_xywh(x + step, y + step, size, size);
                    c.draw_rect(rect, &Paint::solid(Color::BLACK));
                }
            });
        }
    })
}

fn multiply() -> Picture {
    let paint = Paint::solid(Color::new(0.9, 0.8, 0.9, 1.0)).with_blend(BlendMode::Multiply);
    record(|c| {
        for i in 0..50 {
            let at = 20.0 * i as f32;
            c.draw_rect(Rect::from_xywh(at, at, 900.0, 900.0), &paint);
        }
    })
}

fn photo() -> Picture {
    let (width, height) = (4000, 3000);
    let pixels = (0..width * height)
        .flat_map(|i| [(i % 251) as u8, (i / width % 241) as u8, 90, 255])
        .collect();
    let image = Image::from_rgba8(width, height, pixels, AlphaType::Premultiplied).unwrap();
    let source = Rect::from_ltrb(0.0, 0.0, width as f32, height as f32);
    let place = Rect::from_xywh(100.0, 100.0, 800.0, 600.0);
    record(|c| {
        c.draw_image(
            &image,
            source,
            place,
            Sampling::Linear,
            &Paint::solid(Color::BLACK),
        );
    })
}
