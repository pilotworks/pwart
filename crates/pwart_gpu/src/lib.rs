//! GPU renderer. The only library crate allowed to use `wgpu` types.

mod atlas;
mod buffer;
mod context;
mod error;
mod filter_pipeline;
mod filters;
mod images;
mod layers;
mod masks;
mod offscreen;
mod plan;
mod renderer;
mod shape;
mod slots;

pub use context::GpuContext;
pub use error::Error;
pub use offscreen::Offscreen;
pub use renderer::{FrameStats, Renderer, RendererOptions};
/// Re-exported so hosts always use the same `wgpu` version as the renderer.
pub use wgpu;
