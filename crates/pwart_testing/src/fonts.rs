//! Fonts for tests. Bundled, so results do not depend on the machine.

use std::sync::OnceLock;

use pwart_text::{FontFace, ShapeOptions, ShapedText};

/// Noto Sans: Latin with all Vietnamese letters, Greek and Cyrillic.
pub fn sans() -> &'static FontFace {
    static FACE: OnceLock<FontFace> = OnceLock::new();
    FACE.get_or_init(|| FontFace::from_bytes(ttf_noto_sans::REGULAR, 0).unwrap())
}

/// A few hand signs as color bitmaps of 128 pixels (`sbix`).
pub fn emoji() -> &'static FontFace {
    static FACE: OnceLock<FontFace> = OnceLock::new();
    let data = font_test_data::NOTO_HANDWRITING_SBIX;
    FACE.get_or_init(|| FontFace::from_bytes(data, 0).unwrap())
}

/// Drawings in several colors (`COLR` versions 0 and 1) that test every kind of paint.
/// They are in the private use planes, beginning at `U+F0100`.
pub fn color() -> &'static FontFace {
    static FACE: OnceLock<FontFace> = OnceLock::new();
    let data = font_test_data::COLRV0V1_VARIABLE;
    FACE.get_or_init(|| FontFace::from_bytes(data, 0).unwrap())
}

/// A few Latin letters with an axis for the weight.
pub fn variable() -> &'static FontFace {
    static FACE: OnceLock<FontFace> = OnceLock::new();
    let data = font_test_data::CANTARELL_VF_TRIMMED;
    FACE.get_or_init(|| FontFace::from_bytes(data, 0).unwrap())
}

pub fn shape(face: &FontFace, text: &str, size: f32) -> ShapedText {
    face.shape(text, size, &ShapeOptions::default()).unwrap()
}
