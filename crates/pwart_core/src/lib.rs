//! Geometry, color, paint and the display list. Knows nothing about the GPU.
#![forbid(unsafe_code)]

mod affine;
mod canvas;
mod color;
mod geometry;
mod image;
mod paint;
mod path;
mod picture;
mod pixmap;
mod rrect;

pub use affine::Affine;
pub use canvas::Canvas;
pub use color::Color;
pub use geometry::{Point, Rect};
pub use image::{AlphaType, Image, ImageError, WeakImage};
pub use paint::{BlendMode, Paint, Sampling, Shader, Stop, TileMode};
pub use path::{FillRule, Path, PathBuilder, PathElement};
pub use picture::{Op, PaintId, PathId, Picture, RRectId};
pub use pixmap::Pixmap;
pub use rrect::{RRect, Radius};
