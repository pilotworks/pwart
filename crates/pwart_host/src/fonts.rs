//! Finds fonts of the system, and chooses one for every character. Left out: the
//! Unicode rules for mixing left-to-right and right-to-left text.

use std::collections::HashMap;

use fontique::{Collection, GenericFamily, QueryFamily, QueryStatus, SourceCache};
use pwart::text::{FontFace, ShapeOptions};

/// Which font to use, by name or by kind.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FontFamily {
    SansSerif,
    Serif,
    Monospace,
    /// What the system uses for its own windows.
    System,
    Named(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FontStyle {
    /// The first one that has a character is used for it.
    pub families: Vec<FontFamily>,
    /// 400 is normal, and 700 is bold.
    pub weight: u16,
    pub is_italic: bool,
}

impl Default for FontStyle {
    fn default() -> Self {
        Self {
            families: vec![FontFamily::SansSerif],
            weight: 400,
            is_italic: false,
        }
    }
}

/// A font file, an index in it, and the bits of values on its axes.
type FaceKey = (u64, u32, Vec<([u8; 4], u32)>);

#[derive(Default)]
pub struct SystemFonts {
    collection: Collection,
    sources: SourceCache,
    faces: HashMap<FaceKey, Option<FontFace>>,
}

impl SystemFonts {
    /// Splits text into pieces that one font can show, in the usual font.
    pub fn itemize<'t>(&mut self, text: &'t str) -> Vec<(FontFace, &'t str)> {
        self.itemize_styled(text, &FontStyle::default())
    }

    /// The same with a certain font. If the system has none that is bold or italic, the
    /// result is not either: pwart cannot make one from another.
    pub fn itemize_styled<'t>(
        &mut self,
        text: &'t str,
        style: &FontStyle,
    ) -> Vec<(FontFace, &'t str)> {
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
                // Back to the preferred font as soon as it has the character.
                let mut is_same = || {
                    let next = self.find(c, style);
                    next.is_none_or(|next| next.font() == face.font())
                };
                if is_attached || is_joined || is_same() {
                    *piece = &text[start..end];
                    continue;
                }
            }
            if let Some(face) = self.find(c, style) {
                start = index;
                pieces.push((face, &text[start..end]));
            }
        }
        pieces
    }

    /// The first font that has the character, or else the first font.
    pub fn find(&mut self, c: char, style: &FontStyle) -> Option<FontFace> {
        let script = script_of(c);
        let mut query = self.collection.query(&mut self.sources);
        let mut families: Vec<QueryFamily> = Vec::new();
        if is_emoji(c) {
            families.push(GenericFamily::Emoji.into());
        }
        families.extend(style.families.iter().map(|family| match family {
            FontFamily::SansSerif => GenericFamily::SansSerif.into(),
            FontFamily::Serif => GenericFamily::Serif.into(),
            FontFamily::Monospace => GenericFamily::Monospace.into(),
            FontFamily::System => GenericFamily::SystemUi.into(),
            FontFamily::Named(name) => QueryFamily::Named(name),
        }));
        families.push(GenericFamily::SansSerif.into());
        families.push(GenericFamily::SystemUi.into());
        if script.is_none() {
            // Likely to have symbols that the others lack.
            families.push(GenericFamily::Monospace.into());
        }
        // Without this, the first font of a family can be any of its weights.
        query.set_attributes(fontique::Attributes::new(
            fontique::FontWidth::NORMAL,
            if style.is_italic {
                fontique::FontStyle::Italic
            } else {
                fontique::FontStyle::Normal
            },
            fontique::FontWeight::new(f32::from(style.weight)),
        ));
        query.set_families(families);
        if let Some(script) = script {
            query.set_fallbacks(fontique::Script::from_bytes(*script));
        }
        let faces = &mut self.faces;
        let (mut found, mut first) = (None, None);
        query.matches_with(|font| {
            let axes = font.synthesis.variation_settings();
            let axes: Vec<_> = axes.map(|(tag, v)| (tag.to_bytes(), v.to_bits())).collect();
            let face = faces
                .entry((font.blob.id(), font.index, axes))
                .or_insert_with_key(|(_, _, axes)| {
                    let face = FontFace::from_bytes(font.blob.data(), font.index).ok()?;
                    if axes.is_empty() {
                        return Some(face);
                    }
                    let axes: Vec<_> = axes.iter().map(|(t, v)| (*t, f32::from_bits(*v))).collect();
                    Some(face.with_variations(&axes))
                });
            let Some(face) = face else {
                return QueryStatus::Continue;
            };
            first.get_or_insert_with(|| face.clone());
            if !can_show(face, c) {
                return QueryStatus::Continue;
            }
            found = Some(face.clone());
            QueryStatus::Stop
        });
        found.or(first)
    }
}

/// Some fonts have no "ồ", but can put it together from "ô" and an accent. That looks better
/// than a letter from another font.
fn can_show(face: &FontFace, c: char) -> bool {
    let has_accents = matches!(u32::from(c), 0xc0..=0x24f | 0x1e00..=0x1eff);
    face.has_char(c)
        || (has_accents
            && face
                .shape(c.encode_utf8(&mut [0; 4]), 16.0, &ShapeOptions::default())
                .is_ok_and(|shaped| !shaped.has_missing_glyphs()))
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
        0x3040..=0x30ff => b"Jpan",
        0x4e00..=0x9fff => b"Hani",
        0xac00..=0xd7af => b"Hang",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "macos")]
    fn letters_with_accents_stay_in_their_font() {
        let menlo = FontStyle {
            families: vec![FontFamily::Named("Menlo".into())],
            ..FontStyle::default()
        };
        let mut fonts = SystemFonts::default();
        // Menlo has no glyph for the second letter.
        assert_eq!(fonts.itemize_styled("Hồ Gươm", &menlo).len(), 1);
        // Only what it really lacks comes from another font.
        let pieces = fonts.itemize_styled("a天,", &menlo);
        let texts: Vec<_> = pieces.iter().map(|(_, text)| *text).collect();
        assert_eq!(texts, ["a", "天", ","]);
        assert_eq!(pieces[0].0.font(), pieces[2].0.font());
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn bold_and_italic_are_fonts_of_their_own() {
        let mut fonts = SystemFonts::default();
        let mut find = |weight, is_italic| {
            let style = FontStyle {
                families: vec![FontFamily::Named("Georgia".into())],
                weight,
                is_italic,
            };
            fonts.find('x', &style).unwrap().font().clone()
        };
        let all = [
            find(400, false),
            find(700, false),
            find(400, true),
            find(700, true),
        ];
        for (index, font) in all.iter().enumerate() {
            assert!(!all[..index].contains(font));
        }
        assert_eq!(find(700, false), all[1]);
    }
}
