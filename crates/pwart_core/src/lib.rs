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
mod matrix4;
mod paint;
mod path;
mod path_ops;
mod picture;
mod pixmap;
mod program;
mod rrect;
mod stroke;

pub use affine::Affine;
pub use blend::BlendMode;
pub use canvas::Canvas;
pub use color::{Color, ColorRange, ColorSpace};
pub use filter::{BoxShadow, DropShadow, Filter};
pub use font::{Font, GlyphImage, GlyphRun, GlyphSource, PositionedGlyph};
pub use geometry::{Point, Rect};
pub use image::{AlphaType, CopyKey, Image, ImageError, WeakImage};
pub use matrix4::Matrix4;
pub use paint::{ColorStop, LayerPaint, Paint, Sampling, Shader, TileMode};
pub use path::{FillRule, Path, PathBuilder, PathElement};
pub use path_ops::{PathError, PathOp};
pub use picture::{
    FiltersId, GlyphRunId, LayerId, MatrixId, Op, PaintId, PathId, Picture, RRectId, StrokeId,
};
pub use pixmap::Pixmap;
pub use program::{Instruction, Operation, Param, Program, ProgramError};
pub use rrect::{RRect, Radius};
pub use stroke::{Cap, Dash, Join, PaintStyle, Stroke};
