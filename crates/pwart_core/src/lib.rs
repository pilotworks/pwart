//! Geometry, color, paint and the display list. Knows nothing about the GPU.
#![forbid(unsafe_code)]

mod affine;
mod canvas;
mod color;
mod geometry;
mod paint;
mod picture;
mod pixmap;

pub use affine::Affine;
pub use canvas::Canvas;
pub use color::Color;
pub use geometry::{Point, Rect};
pub use paint::{BlendMode, Paint, Shader};
pub use picture::{Op, PaintId, Picture};
pub use pixmap::Pixmap;
