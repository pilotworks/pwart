//! Shows any text in the fonts of the system.

use pwart::{Affine, Canvas, Color, GlyphRun, Paint, Picture, Point, Rect, text::ShapeOptions};
use pwart_host::SystemFonts;
use pwart_testing::scenes::{HEIGHT, WIDTH};

const SIZE: f32 = 24.0;
const MARGIN: f32 = 16.0;

/// Text that is already laid out.
pub struct Paragraph {
    runs: Vec<(GlyphRun, Point)>,
}

impl Paragraph {
    pub fn new(text: &str) -> Self {
        let mut fonts = SystemFonts::default();
        let mut runs = Vec::new();
        let (mut x, mut y) = (MARGIN, MARGIN + SIZE);
        for line in text.split('\n') {
            // Break lines at spaces only.
            for word in line.split_inclusive(' ') {
                let mut pieces = Vec::new();
                for (face, piece) in fonts.itemize(word) {
                    match face.shape(piece, SIZE, &ShapeOptions::default()) {
                        Ok(shaped) => pieces.push(shaped),
                        Err(e) => eprintln!("skipping {piece:?}: {e}"),
                    }
                }
                let width: f32 = pieces.iter().map(|p| p.advance).sum();
                if x > MARGIN && x + width > WIDTH as f32 - MARGIN {
                    (x, y) = (MARGIN, y + SIZE * 1.4);
                }
                for piece in pieces {
                    runs.push((piece.run, Point::new(x, y)));
                    x += piece.advance;
                }
            }
            (x, y) = (MARGIN, y + SIZE * 1.4);
        }
        Self { runs }
    }

    pub fn picture(&self, root: Affine) -> Picture {
        let mut canvas = Canvas::new(Rect::from_ltrb(0.0, 0.0, WIDTH as f32, HEIGHT as f32));
        canvas.concat(root);
        for (run, origin) in &self.runs {
            canvas.draw_glyphs(run, *origin, &Paint::fill(Color::BLACK));
        }
        canvas.finish()
    }
}
