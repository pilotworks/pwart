//! Geometry, color and (from M1) the display list. Knows nothing about the GPU.
#![forbid(unsafe_code)]

mod color;
mod geometry;

pub use color::Color;
pub use geometry::Rect;
