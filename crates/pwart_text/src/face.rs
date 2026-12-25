use std::{
    collections::HashMap,
    fmt,
    hash::Hash,
    sync::{Mutex, PoisonError},
};

use harfrust::{
    GlyphId, Tag,
    font::{
        glyph::outline::{DrawMemory, DrawOptions, PathSink},
        variation::Variation,
    },
};
use pwart_core::{
    Affine, Canvas, Color, FillRule, Font, GlyphImage, GlyphSource, Path, PathBuilder, Picture,
    Point,
};
use read_fonts::types::NameId;

use crate::{bitmap, color};

/// A parsed font file. Cloning is cheap.
#[derive(Clone)]
pub struct FontFace {
    pub(crate) parsed: harfrust::Font,
    palette: u32,
    /// How far glyphs lean to the right for each unit above the baseline.
    pub(crate) lean: f32,
    font: Font,
}

/// Something that can be changed continuously in a variable font, such as the weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axis {
    /// `wght` for weight, `wdth` for width, `opsz` for the size it is made for, `slnt` for
    /// slant, `ital` for italic. Fonts can have others.
    pub tag: [u8; 4],
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

/// Why a font cannot be used, or not for some text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FontError {
    /// Not a font in a supported format, no font at the index, or no glyphs.
    Unsupported,
    /// The shaper gave up on the text.
    Shaping,
}

/// Vertical measures of a font at a certain size.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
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
    /// What browsers slant letters by if there is no italic font: 14 degrees, or one to the
    /// side for four up.
    pub const ITALIC_ANGLE: f32 = 0.244_978_66;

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
        Ok(Self::with_parsed(parsed, 0, 0.0))
    }

    fn with_parsed(parsed: harfrust::Font, palette: u32, lean: f32) -> Self {
        let source = Source {
            has_images: !parsed.bitmap_strikes().is_empty(),
            has_colors: !parsed.color_glyphs().is_empty(),
            image_drop: if is_apple_emoji(&parsed) { 0.125 } else { 0.0 },
            parsed: parsed.clone(),
            palette,
            lean,
            outlines: Cache::new(16_384),
            images: Cache::new(1024),
            pictures: Cache::new(1024),
        };
        Self {
            parsed,
            palette,
            lean,
            font: Font::new(source),
        }
    }

    /// What can be changed in this font. Empty unless it is variable.
    pub fn axes(&self) -> Vec<Axis> {
        let axis = |axis: harfrust::font::variation::Axis| Axis {
            tag: axis.tag().to_be_bytes(),
            min: axis.min_value(),
            default: axis.default_value(),
            max: axis.max_value(),
        };
        self.parsed.axes().iter().map(axis).collect()
    }

    /// The same font with other values on its axes, such as `(*b"wght", 650.0)`. Those that
    /// are not mentioned get their default, also if they were different in `self`. Values
    /// are limited to what the axis allows, and unknown axes are ignored.
    ///
    /// The file is shared, but glyphs are cached for each result separately. Keep it
    /// instead of making it again for every frame.
    pub fn with_variations(&self, values: &[([u8; 4], f32)]) -> Self {
        let values = values
            .iter()
            .filter(|(_, value)| value.is_finite())
            .map(|(tag, value)| Variation::new(Tag::new(tag), *value));
        let parsed = self.parsed.instance_builder().variations(values).build();
        Self::with_parsed(parsed, self.palette, self.lean)
    }

    /// How many sets of colors there are for glyphs with several colors.
    pub fn palette_count(&self) -> u32 {
        self.parsed.palettes().len()
    }

    /// The same font with other colors. Indices that do not exist stand for the first one.
    pub fn with_palette(&self, index: u32) -> Self {
        Self::with_parsed(self.parsed.clone(), index, self.lean)
    }

    /// The same font with all glyphs slanted to the right by an angle in radians, for
    /// families without an italic font. Browsers use [`Self::ITALIC_ANGLE`]. This replaces
    /// the angle of `self`, and does not add to it.
    ///
    /// Letters of a real italic font have other shapes, and look better. Fonts with an axis
    /// such as `slnt` can do this by themselves, see [`with_variations`].
    ///
    /// Everything stays on the baseline, and advances do not change. Angles are limited to
    /// 60 degrees to either side. NaN and infinity count as 0.
    ///
    /// [`with_variations`]: Self::with_variations
    pub fn with_slant(&self, angle: f32) -> Self {
        let angle = if angle.is_finite() { angle } else { 0.0 };
        let limit = std::f32::consts::FRAC_PI_3;
        let lean = angle.clamp(-limit, limit).tan();
        Self::with_parsed(self.parsed.clone(), self.palette, lean)
    }

    /// The handle that canvases and renderers work with.
    pub fn font(&self) -> &Font {
        &self.font
    }

    /// Whether the font has a glyph for a character. Use it to choose a fallback font.
    ///
    /// Without one, shaping may still put the character together from its parts, such as
    /// "ồ" from "ô" and an accent. [`ShapedText::has_missing_glyphs`] tells whether it did.
    ///
    /// [`ShapedText::has_missing_glyphs`]: crate::ShapedText::has_missing_glyphs
    pub fn has_char(&self, c: char) -> bool {
        let glyph = self.parsed.charmap().map_unicode(c);
        glyph.is_some_and(|glyph| glyph.to_u32() != 0)
    }

    /// In the units of `size`.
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
    has_colors: bool,
    /// How much lower images are than the font says, in em units.
    image_drop: f32,
    palette: u32,
    /// See `FontFace`.
    lean: f32,
    outlines: Cache<u32, Path>,
    images: Cache<bitmap::Key, GlyphImage>,
    /// By glyph and the bits of the foreground color.
    pictures: Cache<(u32, [u32; 4]), Picture>,
}

impl GlyphSource for Source {
    fn outline(&self, glyph: u32) -> Option<Path> {
        self.outlines
            .get_or_insert(glyph, || read_outline(&self.parsed, glyph, self.lean))
    }

    fn picture(&self, glyph: u32, foreground: Color) -> Option<Picture> {
        if !self.has_colors {
            return None;
        }
        let Color { r, g, b, a } = foreground;
        let key = (glyph, [r, g, b, a].map(f32::to_bits));
        self.pictures.get_or_insert(key, || {
            let picture = color::read(&self.parsed, self.palette, glyph, foreground)?;
            if self.lean == 0.0 {
                return Some(picture);
            }
            let mut canvas = Canvas::new();
            canvas.draw_picture(&picture, self.slant());
            Some(canvas.finish())
        })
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
        self.images.get_or_insert(key, || {
            let GlyphImage { image, transform } = bitmap::read(&bitmap, halvings, units_per_em)?;
            let lowered = transform.then(Affine::translate(0.0, self.image_drop));
            let transform = lowered.then(self.slant());
            Some(GlyphImage { image, transform })
        })
    }
}

impl Source {
    /// In em units, where y points down.
    fn slant(&self) -> Affine {
        Affine::skew(-self.lean, 0.0)
    }
}

/// macOS draws the images of this font 1/8 of the font size lower than its tables say, and
/// so do all browsers there. Otherwise, emoji are too high next to text. The font does not
/// mention it anywhere, so its name is all there is to go by.
fn is_apple_emoji(font: &harfrust::Font) -> bool {
    let name = font.names().get(NameId::POSTSCRIPT_NAME);
    let name = name.and_then(|name| name.english_or_first());
    name.is_some_and(|name| {
        let name = name.name();
        // The second one is for windows of the system.
        name.starts_with("AppleColorEmoji") || name.starts_with(".AppleColorEmoji")
    })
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

fn read_outline(font: &harfrust::Font, glyph: u32, lean: f32) -> Option<Path> {
    let scale = 1.0 / f32::from(font.units_per_em());
    let mut builder = PathBuilder::new();
    // From font units with y pointing up.
    let to_em = Affine::new(scale, 0.0, lean * scale, -scale, 0.0, 0.0);
    draw_outline(font, GlyphId::new(glyph), to_em, &mut builder)?;
    // Fonts are designed for this rule; contours often overlap.
    let path = builder.finish(FillRule::NonZero);
    (!path.is_empty() && path.is_finite()).then_some(path)
}

/// Adds the outline of a glyph. `transform` starts from font units. `None` if it has none.
pub(crate) fn draw_outline(
    font: &harfrust::Font,
    glyph: GlyphId,
    transform: Affine,
    builder: &mut PathBuilder,
) -> Option<()> {
    let outline = font.outline_glyphs().get(glyph)?;
    let mut sink = Sink { builder, transform };
    outline
        .draw(&DrawOptions::new(), DrawMemory::Scratch, &mut sink)
        .ok()?;
    Some(())
}

struct Sink<'a> {
    builder: &'a mut PathBuilder,
    transform: Affine,
}

impl Sink<'_> {
    fn point(&self, x: f32, y: f32) -> Point {
        self.transform.map_point(Point::new(x, y))
    }
}

impl PathSink for Sink<'_> {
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
