//! Reads fonts and turns text into positioned glyphs.
//!
//! Parsing and shaping is done by `harfrust`. This crate adapts it to the types
//! of `pwart_core`, decodes color bitmaps and caches what renderers ask for.
#![forbid(unsafe_code)]

mod bitmap;
mod color;
mod face;
mod shape;
mod smoothing;

pub use face::{Axis, FontError, FontFace, FontMetrics};
pub use shape::{Direction, ShapeOptions, ShapedText};
pub use smoothing::macos_smoothing;
