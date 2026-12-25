//! GPU renderer. The only library crate allowed to use `wgpu` types.

mod atlas;
mod bounds;
mod buffer;
mod context;
mod damage;
mod error;
mod filter_pipeline;
mod filters;
mod images;
mod layers;
mod masks;
mod offscreen;
mod plan;
mod recorder;
mod renderer;
mod shape;
mod slots;
mod tile_pipeline;
mod tiles;

pub use context::GpuContext;
pub use error::Error;
pub use offscreen::Offscreen;
pub use renderer::{
    Clock, FrameStats, FrameTimes, RenderLimits, Renderer, RendererOptions, TileCache, TiledPicture,
};
pub use tiles::TileStats;
/// Re-exported so hosts always use the same `wgpu` version as the renderer.
pub use wgpu;
