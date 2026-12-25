use std::{ops::Range, str::FromStr};

use harfrust::{Buffer, Feature, Language, ShaperFont, Tag, shape};
use pwart_core::{GlyphRun, Point, PositionedGlyph};

use crate::{FontError, FontFace};

/// In which direction text is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    LeftToRight,
    RightToLeft,
}

/// Everything is guessed from the text by default.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapeOptions {
    /// Guessed from the script if `None`.
    pub direction: Option<Direction>,
    /// BCP 47 language tag such as `vi`. Some fonts draw letters differently
    /// depending on the language.
    pub language: Option<String>,
    /// OpenType features and their values, such as `(*b"liga", 0)`.
    pub features: Vec<([u8; 4], u32)>,
}

/// The result of shaping. All vectors have one entry per glyph, in the order in
/// which glyphs are drawn: from left to right, also for right-to-left text.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapedText {
    /// What to pass to [`Canvas::draw_glyphs`](pwart_core::Canvas::draw_glyphs).
    pub run: GlyphRun,
    /// How far to move on after the whole text.
    pub advance: f32,
    /// How far each glyph moves on.
    pub advances: Vec<f32>,
    /// Byte index of the text each glyph comes from. Several glyphs may share
    /// one, and one glyph may stand for several characters.
    pub clusters: Vec<usize>,
}

impl ShapedText {
    /// True when the font lacks a glyph for some character. Those show up as a
    /// box, unless the text is shaped with a fallback font.
    pub fn has_missing_glyphs(&self) -> bool {
        self.run.glyphs.iter().any(|glyph| glyph.id == 0)
    }

    /// Where a text cursor stands before the character at a byte index, from the start
    /// of the run. `text` is what was shaped.
    ///
    /// A glyph for several characters, such as a ligature, is divided evenly. Only for
    /// text from left to right.
    pub fn position_of(&self, text: &str, index: usize) -> f32 {
        let mut x = 0.0;
        for (cluster, advance) in self.clusters(text.len()) {
            if index >= cluster.end {
                x += advance;
            } else if index > cluster.start {
                let part = &text[cluster.clone()];
                let count = |s: &str| s.chars().filter(|c| !is_mark(*c)).count().max(1);
                let before = text
                    .get(cluster.start..index)
                    .map_or(0, |s| s.chars().filter(|c| !is_mark(*c)).count());
                return x + advance * before as f32 / count(part) as f32;
            } else {
                break;
            }
        }
        x
    }

    /// The byte index of the character boundary that is closest to a position. The
    /// inverse of [`position_of`](Self::position_of).
    pub fn index_at(&self, text: &str, x: f32) -> usize {
        // Far away, rounding would make all distances the same.
        let x = x.clamp(0.0, self.advance.max(0.0));
        let starts = text.char_indices().filter(|(_, c)| !is_mark(*c));
        let boundaries = starts.map(|(index, _)| index).chain([text.len()]);
        let distance = |index: usize| (self.position_of(text, index) - x).abs();
        boundaries
            .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
            .unwrap_or(0)
    }

    /// Text ranges that share their glyphs, and how wide they are.
    fn clusters(&self, end: usize) -> Vec<(Range<usize>, f32)> {
        let mut clusters: Vec<(Range<usize>, f32)> = Vec::new();
        for (start, advance) in self.clusters.iter().zip(&self.advances) {
            match clusters.last_mut() {
                Some((range, sum)) if range.start == *start => *sum += advance,
                last => {
                    if let Some((range, _)) = last {
                        range.end = *start;
                    }
                    clusters.push((*start..end, *advance));
                }
            }
        }
        clusters
    }
}

/// Belongs to the character before, so a cursor never stands in front of it.
fn is_mark(c: char) -> bool {
    matches!(
        u32::from(c),
        0x300..=0x36f | 0x200d | 0xfe00..=0xfe0f | 0x1f3fb..=0x1f3ff
    )
}

impl FontFace {
    /// Turns text into glyphs, applying ligatures, kerning and mark placement.
    ///
    /// The whole text must use the same script and direction. Splitting mixed
    /// text, choosing fallback fonts and breaking lines is up to the caller.
    pub fn shape(
        &self,
        text: &str,
        size: f32,
        options: &ShapeOptions,
    ) -> Result<ShapedText, FontError> {
        let mut buffer = Buffer::new();
        buffer.push_str(text);
        if let Some(direction) = options.direction {
            buffer.set_direction(match direction {
                Direction::LeftToRight => harfrust::Direction::LeftToRight,
                Direction::RightToLeft => harfrust::Direction::RightToLeft,
            });
        }
        let language = options.language.as_deref();
        buffer.set_language(language.and_then(|tag| Language::from_str(tag).ok()));
        // Only fills in what is not set yet.
        buffer.guess_segment_properties();
        let features: Vec<Feature> = options
            .features
            .iter()
            .map(|(tag, value)| Feature::new(Tag::new(tag), *value, ..))
            .collect();
        let shaper_options = harfrust::ShapeOptions::new().features(&features);
        shape(&ShaperFont::new(&self.parsed), &mut buffer, shaper_options)
            .map_err(|_| FontError::Shaping)?;

        let scale = size / f32::from(self.parsed.units_per_em());
        let count = buffer.len();
        let mut glyphs = Vec::with_capacity(count);
        let mut advances = Vec::with_capacity(count);
        let mut clusters = Vec::with_capacity(count);
        // Summed up in font units, so rounding errors do not pile up.
        let (mut x, mut y) = (0_i64, 0_i64);
        for (info, position) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
            let glyph_x = x + i64::from(position.x_offset);
            let glyph_y = y + i64::from(position.y_offset);
            // Font units have y pointing up. What is higher, such as an accent, is also further
            // to the side in a slanted font.
            let (glyph_x, glyph_y) = (glyph_x as f32 * scale, glyph_y as f32 * scale);
            glyphs.push(PositionedGlyph {
                id: info.glyph_id,
                offset: Point::new(glyph_x + self.lean * glyph_y, -glyph_y),
            });
            advances.push(position.x_advance as f32 * scale);
            clusters.push(info.cluster as usize);
            x += i64::from(position.x_advance);
            y += i64::from(position.y_advance);
        }
        Ok(ShapedText {
            run: GlyphRun {
                font: self.font().clone(),
                size,
                glyphs: glyphs.into(),
            },
            advance: x as f32 * scale,
            advances,
            clusters,
        })
    }
}
