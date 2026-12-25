//! GPU renderer. Turns pictures into passes and draw calls for any graphics API that
//! implements [`Backend`](pwart_hal::Backend). It does not know which ones exist.
#![forbid(unsafe_code)]

mod atlas;
mod bounds;
mod buffer;
mod compute;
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

pub use error::Error;
pub use masks::PathMethod;
pub use offscreen::{OFFSCREEN_FORMAT, Offscreen};
/// What a graphics API has to provide.
pub use pwart_hal as hal;
pub use renderer::{
    Clock, FrameStats, FrameTimes, RenderLimits, Renderer, RendererOptions, TileCache, TiledPicture,
};
pub use tiles::TileStats;
