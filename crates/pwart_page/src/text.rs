//! Turns words into glyphs, and remembers them.

use std::{collections::HashMap, rc::Rc};

use pwart::text::{FontMetrics, ShapeOptions, ShapedText};
use pwart_host::SystemFonts;
pub use pwart_host::{FontFamily, FontStyle};

use crate::style::{LineHeight, Style};

pub struct Typesetter {
    fonts: SystemFonts,
    /// By font, bits of the size, and text.
    words: HashMap<(Rc<FontStyle>, u32), HashMap<String, Rc<Word>>>,
    metrics: HashMap<(Rc<FontStyle>, u32), FontMetrics>,
    /// Device pixels per layout pixel.
    scale: f32,
}

impl Default for Typesetter {
    fn default() -> Self {
        Self {
            fonts: SystemFonts::default(),
            words: HashMap::new(),
            metrics: HashMap::new(),
            scale: 1.0,
        }
    }
}

/// Text that is never broken, in one font size.
#[derive(Debug)]
pub struct Word {
    /// One for each font that is needed, one after another.
    pub pieces: Vec<ShapedText>,
    pub advance: f32,
}

/// How far something reaches from the baseline, up and down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Extent {
    pub above: f32,
    pub below: f32,
}

impl Extent {
    pub fn union(self, other: Self) -> Self {
        Self {
            above: self.above.max(other.above),
            below: self.below.max(other.below),
        }
    }
}

impl Typesetter {
    pub fn word(&mut self, text: &str, style: &Style) -> Rc<Word> {
        let words = self.words.entry(key(style)).or_default();
        if let Some(word) = words.get(text) {
            return word.clone();
        }
        let mut pieces = Vec::new();
        for (face, piece) in self.fonts.itemize_styled(text, &style.font) {
            // No glyphs are better than no page.
            if let Ok(shaped) = face.shape(piece, style.font_size, &ShapeOptions::default()) {
                pieces.push(shaped);
            }
        }
        let advance = pieces.iter().map(|piece| piece.advance).sum();
        let word = Rc::new(Word { pieces, advance });
        words.insert(text.to_string(), word.clone());
        word
    }

    /// Lines are placed on whole device pixels, so their height depends on the scale.
    pub fn set_scale(&mut self, scale: f32) {
        if self.scale != scale {
            self.scale = scale;
            self.metrics.clear();
        }
    }

    /// Measures of the first font, in whole device pixels as in Chrome.
    pub fn metrics(&mut self, style: &Style) -> FontMetrics {
        let (fonts, scale) = (&mut self.fonts, self.scale);
        let found = self.metrics.entry(key(style)).or_insert_with(|| {
            let Some(face) = fonts.find('x', &style.font) else {
                return FontMetrics::default();
            };
            let mut metrics = face.metrics(style.font_size);
            let round = |v: f32| (v * scale).round() / scale;
            metrics.ascent = round(metrics.ascent);
            metrics.descent = round(metrics.descent);
            metrics.line_gap = round(metrics.line_gap);
            if is_tightened(style) {
                metrics.ascent += round((metrics.ascent + metrics.descent) * 0.15);
            }
            metrics
        });
        *found
    }

    /// The space that text of an element takes up in its line. A line height that differs
    /// from that of the letters is made up for equally above and below.
    pub fn line_extent(&mut self, style: &Style) -> Extent {
        let metrics = self.metrics(style);
        let letters = metrics.ascent + metrics.descent;
        let height = match style.line_height {
            LineHeight::Normal => letters + metrics.line_gap,
            LineHeight::Factor(factor) => style.font_size * factor,
            LineHeight::Px(height) => height,
        };
        let half = (height - letters) / 2.0;
        let above = metrics.ascent + (half * self.scale).floor() / self.scale;
        Extent {
            above,
            below: height - above,
        }
    }
}

/// Three old fonts of macOS have less space between lines than their counterparts on
/// Windows. Browsers add some, so that pages look the same.
fn is_tightened(style: &Style) -> bool {
    let is_old = match style.font.families.first() {
        Some(FontFamily::Named(name)) => {
            let old = ["Courier", "Helvetica", "Times"];
            old.iter().any(|old| name.eq_ignore_ascii_case(old))
        }
        Some(FontFamily::System) => false,
        // What these are on macOS.
        Some(FontFamily::Serif | FontFamily::SansSerif | FontFamily::Monospace) | None => true,
    };
    cfg!(target_os = "macos") && is_old
}

fn key(style: &Style) -> (Rc<FontStyle>, u32) {
    (style.font.clone(), style.font_size.to_bits())
}
