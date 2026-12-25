//! Shows any text in the fonts of the system. A small example of what a host has
//! to do itself: find fonts, choose a fallback for each character, break lines.
//! Left out: the Unicode rules for mixing left-to-right and right-to-left text.

use std::collections::HashMap;

use fontique::{Collection, GenericFamily, QueryFamily, QueryStatus, SourceCache};
use pwart::{
    Affine, Canvas, Color, GlyphRun, Paint, Picture, Point, Rect,
    text::{FontFace, ShapeOptions},
};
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

#[derive(Default)]
struct SystemFonts {
    collection: Collection,
    sources: SourceCache,
    /// By font file and index in it.
    faces: HashMap<(u64, u32), Option<FontFace>>,
}

impl SystemFonts {
    /// Splits text into pieces that one font can show.
    fn itemize<'t>(&mut self, text: &'t str) -> Vec<(FontFace, &'t str)> {
        let mut pieces: Vec<(FontFace, &str)> = Vec::new();
        let mut start = 0;
        for (index, c) in text.char_indices() {
            let end = index + c.len_utf8();
            if let Some((face, piece)) = pieces.last_mut() {
                // Joiners, marks and selectors belong to the character before.
                let is_attached = matches!(
                    u32::from(c),
                    0x300..=0x36f | 0x200d | 0xfe00..=0xfe0f | 0x1f3fb..=0x1f3ff
                );
                let is_joined = text[start..index].ends_with('\u{200d}');
                let is_same = !is_emoji(c) && face.has_char(c) && !piece.contains(is_emoji);
                if is_attached || is_joined || is_same || (is_emoji(c) && piece.contains(is_emoji))
                {
                    *piece = &text[start..end];
                    continue;
                }
            }
            if let Some(face) = self.find(c) {
                start = index;
                pieces.push((face, &text[start..end]));
            }
        }
        pieces
    }

    /// The first font that has the character, or else the first font.
    fn find(&mut self, c: char) -> Option<FontFace> {
        let script = script_of(c);
        let mut query = self.collection.query(&mut self.sources);
        let preferred = if is_emoji(c) {
            GenericFamily::Emoji
        } else {
            GenericFamily::SansSerif
        };
        let mut families = vec![preferred, GenericFamily::SansSerif, GenericFamily::SystemUi];
        if script.is_none() {
            // Likely to have symbols that the others lack.
            families.push(GenericFamily::Monospace);
        }
        query.set_families(families.into_iter().map(QueryFamily::Generic));
        if let Some(script) = script {
            query.set_fallbacks(fontique::Script::from_bytes(*script));
        }
        let faces = &mut self.faces;
        let (mut found, mut first) = (None, None);
        query.matches_with(|font| {
            let face = faces
                .entry((font.blob.id(), font.index))
                .or_insert_with(|| FontFace::from_bytes(font.blob.data(), font.index).ok());
            let Some(face) = face else {
                return QueryStatus::Continue;
            };
            first.get_or_insert_with(|| face.clone());
            if !face.has_char(c) {
                return QueryStatus::Continue;
            }
            found = Some(face.clone());
            QueryStatus::Stop
        });
        found.or(first)
    }
}

fn is_emoji(c: char) -> bool {
    matches!(u32::from(c), 0x2600..=0x27bf | 0x1f000..=0x1faff)
}

/// Enough to demonstrate fallback. A real host would use the Unicode tables.
fn script_of(c: char) -> Option<&'static [u8; 4]> {
    Some(match u32::from(c) {
        0x0590..=0x05ff => b"Hebr",
        0x0600..=0x06ff => b"Arab",
        0x0900..=0x097f => b"Deva",
        0x0e00..=0x0e7f => b"Thai",
        0x3040..=0x30ff => b"Hira",
        0x4e00..=0x9fff => b"Hani",
        0xac00..=0xd7af => b"Hang",
        _ => return None,
    })
}
