//! 2D graphics on the GPU.
//!
//! Drawing takes two steps. A [`Canvas`] records commands into a [`Picture`], which knows
//! nothing about the GPU. A [`gpu::Renderer`] then draws the picture into a texture.
//!
//! ```
//! use pwart::{Canvas, Color, Paint, Point, RRect, Rect};
//!
//! let mut canvas = Canvas::new();
//! let button = RRect::uniform(Rect::from_xywh(20.0, 20.0, 160.0, 48.0), 12.0);
//! canvas.draw_rrect(&button, &Paint::solid(Color::from_rgba8(0x33, 0x66, 0xff, 0xff)));
//! canvas.draw_circle(Point::new(44.0, 44.0), 8.0, &Paint::solid(Color::WHITE));
//! let picture = canvas.finish();
//!
//! // Without a GPU: slow, but always possible.
//! let image = pwart::raster::render(&picture, 200, 88, Some(Color::WHITE));
//! assert_eq!(image.pixel(100, 44), [0x33, 0x66, 0xff, 0xff]);
//! ```
//!
//! - [`text`] reads fonts and turns strings into glyphs.
//! - [`gpu`] draws pictures with any graphics API that implements [`gpu::hal::Backend`].
//!   Those that come with pwart are in [`backend`], each one behind a feature.
//! - [`raster`] draws pictures on the CPU, for tests and images without a GPU.
//! - [`display_list`] shows what is in a picture, for renderers and tools of your own.
//!
//! The [guide] explains everything step by step.
//!
//! [guide]: https://github.com/pilotworks/pwart/blob/main/docs/guide.md
#![forbid(unsafe_code)]

pub use pwart_core::{
    Affine, AlphaType, BlendMode, BoxShadow, Canvas, Cap, Color, ColorRange, ColorSpace, ColorStop,
    Dash, DropShadow, FillRule, Filter, Font, GlyphImage, GlyphRun, GlyphSource, Image, ImageError,
    Join, LayerPaint, Matrix4, Paint, PaintStyle, Param, Path, PathBuilder, PathElement, PathError,
    PathOp, Picture, Pixmap, Point, PositionedGlyph, Program, ProgramError, RRect, Radius, Rect,
    Sampling, Shader, Stroke, TileMode,
};
pub use pwart_gpu as gpu;
pub use pwart_text as text;

/// The CPU renderer. It is the reference for what pictures look like, and slow.
pub mod raster {
    pub use pwart_raster::{prepare_images, render, render_wide};
}

/// What a [`Picture`] consists of. Only needed for renderers and tools of your own.
///
/// This follows what renderers need, and changes more often than everything else.
pub mod display_list {
    pub use pwart_core::{
        FiltersId, GlyphRunId, Instruction, LayerId, MatrixId, Op, Operation, PaintId, PathId,
        RRectId, StrokeId, WeakImage,
    };
}

/// The graphics APIs that pwart can draw with.
///
/// Vulkan, Direct3D 12 and OpenGL have a place in the workspace, but no code yet. Until
/// then, `wgpu` covers their platforms.
pub mod backend {
    #[cfg(all(feature = "metal", target_vendor = "apple"))]
    pub use pwart_metal as metal;
    #[cfg(feature = "wgpu")]
    pub use pwart_wgpu as wgpu;
}

/// Runs the code in the guide as tests, so that it stays correct.
#[cfg(doctest)]
#[doc = include_str!("../../../docs/guide.md")]
struct Guide;

/// The same for the page on crates.io.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
