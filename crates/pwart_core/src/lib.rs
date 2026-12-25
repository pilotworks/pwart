//! Geometry, color, paint and the display list. Knows nothing about the GPU.
#![forbid(unsafe_code)]

mod affine;
mod blend;
mod canvas;
mod color;
mod filter;
mod font;
mod geometry;
mod image;
mod paint;
mod path;
mod picture;
mod pixmap;
mod rrect;
mod stroke;

pub use affine::Affine;
pub use blend::BlendMode;
pub use canvas::Canvas;
pub use color::Color;
pub use filter::{BoxShadow, DropShadow, Filter};
pub use font::{Font, GlyphImage, GlyphRun, GlyphSource, PositionedGlyph};
pub use geometry::{Point, Rect};
pub use image::{AlphaType, CopyKey, Image, ImageError, WeakImage};
pub use paint::{LayerPaint, Paint, Sampling, Shader, Stop, TileMode};
pub use path::{FillRule, Path, PathBuilder, PathElement};
pub use picture::{
    FiltersId, GlyphRunId, LayerId, Op, PaintId, PathId, Picture, RRectId, StrokeId,
};
pub use pixmap::Pixmap;
pub use rrect::{RRect, Radius};
pub use stroke::{Cap, Dash, Join, Stroke, Style};
