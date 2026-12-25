use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::{Affine, Color, Image, Path, Picture, Point};

/// Where the shapes of glyphs come from. Implemented by `pwart_text` for font
/// files; hosts can implement it for their own glyphs, such as icons.
///
/// All functions use em units: the font size is 1, the origin is on the
/// baseline, and y points down.
///
/// Return the same `Path` and `Image` again for the same glyph. Renderers find
/// their cached copies by id.
pub trait GlyphSource: Send + Sync {
    /// `None` when the glyph has no outline, as for spaces.
    fn outline(&self, glyph: u32) -> Option<Path>;

    /// Drawing in several colors to use instead of anything else. `foreground` is the color
    /// of the text, and always opaque.
    ///
    /// This is copied into the picture while text is being recorded.
    fn picture(&self, _glyph: u32, _foreground: Color) -> Option<Picture> {
        None
    }

    /// Color image to use instead of the outline, as for emoji.
    ///
    /// `size` is the font size in device pixels. The image should have close to
    /// that resolution, or renderers have to shrink it again for every size.
    fn image(&self, glyph: u32, size: f32) -> Option<GlyphImage>;
}

/// A glyph in the form of pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphImage {
    pub image: Image,
    /// Maps image pixels to em units.
    pub transform: Affine,
}

/// Handle to the glyphs of a font. Cloning is cheap.
///
/// Two fonts are equal only if one is a clone of the other.
#[derive(Clone)]
pub struct Font {
    inner: Arc<Inner>,
}

struct Inner {
    id: u64,
    source: Box<dyn GlyphSource>,
}

impl Font {
    /// Every call makes a different font, even with the same source.
    pub fn new(source: impl GlyphSource + 'static) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Self {
            inner: Arc::new(Inner {
                id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                source: Box::new(source),
            }),
        }
    }

    /// Unique for the lifetime of the process, shared by clones.
    pub fn id(&self) -> u64 {
        self.inner.id
    }

    /// See [`GlyphSource::outline`].
    pub fn outline(&self, glyph: u32) -> Option<Path> {
        self.inner.source.outline(glyph)
    }

    /// See [`GlyphSource::picture`].
    pub fn picture(&self, glyph: u32, foreground: Color) -> Option<Picture> {
        self.inner.source.picture(glyph, foreground)
    }

    /// See [`GlyphSource::image`].
    pub fn image(&self, glyph: u32, size: f32) -> Option<GlyphImage> {
        self.inner.source.image(glyph, size)
    }
}

impl PartialEq for Font {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl fmt::Debug for Font {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Font#{}", self.id())
    }
}

/// One glyph of a [`GlyphRun`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionedGlyph {
    /// Its number in the font. Not a character.
    pub id: u32,
    /// From the origin of the run to the origin of the glyph.
    pub offset: Point,
}

/// Glyphs of one font at one size, already laid out.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphRun {
    pub font: Font,
    /// Font size in local units.
    pub size: f32,
    pub glyphs: Arc<[PositionedGlyph]>,
}
