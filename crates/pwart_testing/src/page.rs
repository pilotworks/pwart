//! A long page like those on the web, for everything about scrolling.

use std::sync::{Arc, OnceLock};

use pwart_core::{
    Affine, AlphaType, BoxShadow, Canvas, Color, FillRule, GlyphRun, Image, LayerPaint, Paint,
    Path, PathBuilder, Picture, Point, RRect, Rect, Sampling, Shader, Stop, Stroke, TileMode,
};

use crate::fonts::{sans, shape};

const COLUMNS: u32 = 3;
const CARD: Rect = Rect::from_ltrb(0.0, 0.0, 440.0, 330.0);
const GAP: f32 = 30.0;
const MARGIN: f32 = 66.0;

/// Width in layout pixels.
pub const PAGE_WIDTH: f32 = 1512.0;

/// Cards in three columns, with text, images, icons, shadows and a few groups with
/// an opacity.
pub struct Page {
    /// Number of cards.
    pub cards: u32,
    /// Device pixels per layout pixel.
    pub scale: f32,
    /// Shows a text cursor in the first card.
    pub cursor: bool,
}

impl Page {
    /// Height in layout pixels.
    pub fn height(&self) -> f32 {
        let rows = self.cards.div_ceil(COLUMNS);
        rows as f32 * (CARD.height() + GAP) + GAP
    }

    /// The cursor in device pixels.
    pub fn cursor_rect(&self) -> Rect {
        let card = Self::card_position(0);
        let local = Rect::from_xywh(card.x + 180.0, card.y + 136.0, 2.0, 22.0);
        Affine::scale(self.scale, self.scale).map_rect_bounds(local)
    }

    /// Records everything from scratch, like a browser after a change.
    pub fn picture(&self) -> Picture {
        self.scrolled(0.0)
    }

    /// The same, moved up by some device pixels.
    pub fn scrolled(&self, by: f32) -> Picture {
        let area = Rect::from_ltrb(0.0, 0.0, PAGE_WIDTH, self.height());
        let to_device = Affine::scale(self.scale, self.scale);
        let mut canvas = Canvas::new(to_device.map_rect_bounds(area));
        canvas.concat(Affine::translate(0.0, -by));
        canvas.save();
        canvas.concat(to_device);
        canvas.draw_rect(area, &Paint::fill(BACKGROUND));
        for index in 0..self.cards {
            let Point { x, y } = Self::card_position(index);
            canvas.with_save(|c| {
                c.concat(Affine::translate(x, y));
                card(c, index);
            });
        }
        canvas.restore();
        if self.cursor {
            canvas.draw_rect(self.cursor_rect(), &Paint::fill(Color::BLACK));
        }
        canvas.finish()
    }

    fn card_position(index: u32) -> Point {
        let (column, row) = (index % COLUMNS, index / COLUMNS);
        Point::new(
            MARGIN + column as f32 * (CARD.width() + GAP),
            GAP + row as f32 * (CARD.height() + GAP),
        )
    }
}

const BACKGROUND: Color = Color::new(0.96, 0.96, 0.97, 1.0);
const INK: Color = Color::new(0.1, 0.1, 0.12, 1.0);
const GRAY: Color = Color::new(0.45, 0.45, 0.5, 1.0);

/// Things that a browser keeps, too, when it records a page again.
struct Assets {
    title: Vec<GlyphRun>,
    lines: Vec<GlyphRun>,
    button: GlyphRun,
    photos: Vec<Image>,
    heart: Path,
}

fn assets() -> &'static Assets {
    static ASSETS: OnceLock<Assets> = OnceLock::new();
    ASSETS.get_or_init(|| {
        let run = |text: &str, size| shape(sans(), text, size).run;
        let titles = [
            "Bãi biển Mỹ Khê",
            "Phố cổ Hội An",
            "Vịnh Hạ Long",
            "Đỉnh Fansipan",
        ];
        let lines = [
            "Cách trung tâm 6 km về phía đông, mở cửa cả ngày lẫn đêm.",
            "The quick brown fox jumps over the lazy dog, again and again.",
            "Sáng sớm là lúc đẹp nhất để ngắm mặt trời mọc trên biển.",
            "Opening hours: 08:00 to 17:30, closed on public holidays.",
            "Из центра можно доехать на автобусе номер 16 за 20 минут.",
        ];
        Assets {
            title: titles.iter().map(|t| run(t, 20.0)).collect(),
            lines: lines.iter().map(|t| run(t, 14.0)).collect(),
            button: run("Đặt phòng", 14.0),
            photos: (0..4).map(photo).collect(),
            heart: heart(),
        }
    })
}

fn card(c: &mut Canvas, index: u32) {
    let assets = assets();
    let pick = |count: usize| index as usize % count;
    let outline = RRect::uniform(CARD, 14.0);
    let shadow = BoxShadow {
        offset: Point::new(0.0, 4.0),
        blur_sigma: 9.0,
        spread: 0.0,
        color: Color::new(0.0, 0.0, 0.1, 0.18),
        inset: false,
    };
    c.draw_box_shadow(&outline, &shadow);
    c.draw_rrect(&outline, &Paint::fill(Color::WHITE));
    c.with_save(|c| {
        c.clip_rrect(&outline);
        let photo = &assets.photos[pick(assets.photos.len())];
        let source = Rect::from_ltrb(0.0, 0.0, photo.width() as f32, photo.height() as f32);
        let paint = Paint::fill(Color::BLACK);
        let place = Rect::from_ltrb(0.0, 0.0, CARD.right, 120.0);
        c.draw_image(photo, source, place, Sampling::Linear, &paint);
    });
    let title = &assets.title[pick(assets.title.len())];
    c.draw_glyphs(title, Point::new(20.0, 154.0), &Paint::fill(INK));
    for line in 0..5 {
        let run = &assets.lines[pick(1000).wrapping_add(line) % assets.lines.len()];
        let y = 184.0 + 20.0 * line as f32;
        c.draw_glyphs(run, Point::new(20.0, y), &Paint::fill(GRAY));
    }
    let button = RRect::uniform(Rect::from_xywh(20.0, 284.0, 110.0, 30.0), 15.0);
    let gradient = Shader::LinearGradient {
        start: Point::new(0.0, 284.0),
        end: Point::new(0.0, 314.0),
        stops: Arc::from([
            Stop::new(0.0, Color::new(0.39, 0.4, 0.95, 1.0)),
            Stop::new(1.0, Color::new(0.31, 0.27, 0.9, 1.0)),
        ]),
        tile: TileMode::Clamp,
    };
    let sold_out = LayerPaint::new().with_alpha(0.5);
    let draw_button = |c: &mut Canvas| {
        c.draw_rrect(&button, &Paint::new(gradient.clone()));
        c.draw_glyphs(
            &assets.button,
            Point::new(41.0, 304.0),
            &Paint::fill(Color::WHITE),
        );
    };
    if index.is_multiple_of(5) {
        c.with_layer(None, &sold_out, draw_button);
    } else {
        draw_button(c);
    }
    c.with_save(|c| {
        c.concat(Affine::translate(396.0, 288.0));
        let paint = Paint::fill(Color::new(0.9, 0.2, 0.3, 1.0));
        let paint = if index.is_multiple_of(3) {
            paint
        } else {
            paint.with_stroke(Stroke::new(2.0))
        };
        c.draw_path(&assets.heart, &paint);
    });
    let border = Paint::fill(Color::new(0.0, 0.0, 0.0, 0.1)).with_stroke(Stroke::new(1.0));
    c.draw_rrect(&RRect::uniform(CARD.outset(-0.5, -0.5), 13.5), &border);
}

fn heart() -> Path {
    let mut builder = PathBuilder::new();
    let p = Point::new;
    builder
        .move_to(p(12.0, 21.0))
        .cubic_to(p(5.0, 15.0), p(1.0, 12.0), p(1.0, 7.0))
        .cubic_to(p(1.0, 1.0), p(9.0, 0.0), p(12.0, 6.0))
        .cubic_to(p(15.0, 0.0), p(23.0, 1.0), p(23.0, 7.0))
        .cubic_to(p(23.0, 12.0), p(19.0, 15.0), p(12.0, 21.0))
        .close();
    builder.finish(FillRule::NonZero)
}

/// A landscape of hills, large enough to need a texture of its own.
fn photo(seed: u32) -> Image {
    let (width, height) = (880, 240);
    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (
                x as f32 / 140.0 + seed as f32 * 1.7,
                y as f32 / height as f32,
            );
            let hill = 0.55 + 0.2 * u.sin() + 0.08 * (2.3 * u).cos();
            let far = 0.4 + 0.15 * (0.6 * u + 2.0).sin();
            let color = if v > hill {
                [60, 130 + seed * 20, 80]
            } else if v > far {
                [110, 150, 170]
            } else {
                [150 + (v * 200.0) as u32, 190, 240]
            };
            pixels.extend(color.map(|c| c.min(255) as u8));
            pixels.push(255);
        }
    }
    Image::from_rgba8(
        width as u32,
        height as u32,
        pixels,
        AlphaType::Premultiplied,
    )
    .unwrap()
}
