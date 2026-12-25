use std::{
    collections::HashMap,
    fmt,
    hash::Hash,
    sync::{Mutex, PoisonError},
};

use harfrust::{
    GlyphId,
    font::glyph::outline::{DrawMemory, DrawOptions, PathSink},
};
use pwart_core::{FillRule, Font, GlyphImage, GlyphSource, Path, PathBuilder, Point};

use crate::bitmap;

/// A parsed font file. Cloning is cheap.
#[derive(Clone)]
pub struct FontFace {
    pub(crate) parsed: harfrust::Font,
    font: Font,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontError {
    /// Not a font in a supported format, no font at the index, or no glyphs.
    Unsupported,
    /// The shaper gave up on the text.
    Shaping,
}

/// Vertical measures of a font at a certain size.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FontMetrics {
    /// Height above the baseline.
    pub ascent: f32,
    /// Depth below the baseline, as a positive number.
    pub descent: f32,
    /// Recommended extra space between lines.
    pub line_gap: f32,
    /// From the baseline down to the top of the underline.
    pub underline_offset: f32,
    pub underline_thickness: f32,
}

impl FontFace {
    /// `index` selects a font in a collection (`.ttc`), and is 0 otherwise.
    ///
    /// Fonts from the web are untrusted data. Broken ones are either rejected
    /// here or lack glyphs later.
    pub fn from_bytes(data: impl Into<Vec<u8>>, index: u32) -> Result<Self, FontError> {
        let parsed = harfrust::Font::new(data.into(), index).ok_or(FontError::Unsupported)?;
        // What is left of a truncated file, for example.
        if parsed.units_per_em() == 0 || parsed.num_glyphs() == 0 {
            return Err(FontError::Unsupported);
        }
        let source = Source {
            has_images: !parsed.bitmap_strikes().is_empty(),
            parsed: parsed.clone(),
            outlines: Cache::new(16_384),
            images: Cache::new(1024),
        };
        Ok(Self {
            parsed,
            font: Font::new(source),
        })
    }

    /// The handle that canvases and renderers work with.
    pub fn font(&self) -> &Font {
        &self.font
    }

    /// Whether the font can show a character at all. Use it to choose a
    /// fallback font.
    pub fn has_char(&self, c: char) -> bool {
        let glyph = self.parsed.charmap().map_unicode(c);
        glyph.is_some_and(|glyph| glyph.to_u32() != 0)
    }

    pub fn metrics(&self, size: f32) -> FontMetrics {
        let scale = f64::from(size) / f64::from(self.parsed.units_per_em());
        let line = self.parsed.metrics().h_line();
        let underline = self.parsed.style_metrics().underline;
        FontMetrics {
            ascent: line.map_or(0.0, |l| (l.ascender.to_f64() * scale) as f32),
            descent: line.map_or(0.0, |l| (-l.descender.to_f64() * scale) as f32),
            line_gap: line.map_or(0.0, |l| (l.line_gap.to_f64() * scale) as f32),
            underline_offset: underline.map_or(0.0, |u| (-u.position.to_f64() * scale) as f32),
            underline_thickness: underline.map_or(0.0, |u| (u.thickness.to_f64() * scale) as f32),
        }
    }
}

impl fmt::Debug for FontFace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FontFace({:?})", self.font)
    }
}

impl fmt::Display for FontError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unsupported => "not a usable font, or no font at this index",
            Self::Shaping => "the text could not be shaped",
        })
    }
}

impl std::error::Error for FontError {}

struct Source {
    parsed: harfrust::Font,
    /// Saves looking for images in the vast majority of fonts.
    has_images: bool,
    outlines: Cache<u32, Path>,
    images: Cache<bitmap::Key, GlyphImage>,
}

impl GlyphSource for Source {
    fn outline(&self, glyph: u32) -> Option<Path> {
        self.outlines
            .get_or_insert(glyph, || read_outline(&self.parsed, glyph))
    }

    fn image(&self, glyph: u32, size: f32) -> Option<GlyphImage> {
        if !self.has_images {
            return None;
        }
        let strikes = self.parsed.bitmap_strikes();
        let bitmap = strikes.select_bitmap(GlyphId::new(glyph), Some(size))?;
        let halvings = bitmap::halvings(f32::from(bitmap.ppem()), size);
        let key = (glyph, bitmap.ppem(), halvings);
        let units_per_em = self.parsed.units_per_em();
        self.images
            .get_or_insert(key, || bitmap::read(&bitmap, halvings, units_per_em))
    }
}

/// Remembers results, including that there is none. Starts over when full, which
/// is crude but bounds the memory.
struct Cache<K, V> {
    capacity: usize,
    entries: Mutex<HashMap<K, Option<V>>>,
}

impl<K: Eq + Hash, V: Clone> Cache<K, V> {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Mutex::default(),
        }
    }

    fn get_or_insert(&self, key: K, make: impl FnOnce() -> Option<V>) -> Option<V> {
        // Entries are complete at all times, so a panic elsewhere does no harm.
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(value) = entries.get(&key) {
            return value.clone();
        }
        if entries.len() >= self.capacity {
            entries.clear();
        }
        let value = make();
        entries.insert(key, value.clone());
        value
    }
}

fn read_outline(font: &harfrust::Font, glyph: u32) -> Option<Path> {
    let outline = font.outline_glyphs().get(GlyphId::new(glyph))?;
    let mut sink = Sink {
        builder: PathBuilder::new(),
        scale: 1.0 / f32::from(font.units_per_em()),
    };
    outline
        .draw(&DrawOptions::new(), DrawMemory::Scratch, &mut sink)
        .ok()?;
    // Fonts are designed for this rule; contours often overlap.
    let path = sink.builder.finish(FillRule::NonZero);
    (!path.is_empty() && path.is_finite()).then_some(path)
}

/// Converts from font units with y pointing up.
struct Sink {
    builder: PathBuilder,
    scale: f32,
}

impl Sink {
    fn point(&self, x: f32, y: f32) -> Point {
        Point::new(x * self.scale, -y * self.scale)
    }
}

impl PathSink for Sink {
    fn move_to(&mut self, x: f32, y: f32) {
        self.builder.move_to(self.point(x, y));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.builder.line_to(self.point(x, y));
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.builder.quad_to(self.point(cx, cy), self.point(x, y));
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.builder
            .cubic_to(self.point(cx0, cy0), self.point(cx1, cy1), self.point(x, y));
    }

    fn close(&mut self) {
        self.builder.close();
    }
}
