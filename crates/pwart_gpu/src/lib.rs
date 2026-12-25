//! GPU renderer. The only library crate allowed to use `wgpu` types.

mod context;
mod demo;
mod error;
mod offscreen;
mod renderer;

pub use context::GpuContext;
pub use demo::DemoScene;
pub use error::Error;
pub use offscreen::{Offscreen, Pixels};
pub use renderer::{Renderer, RendererOptions};
/// Re-exported so hosts always use the same `wgpu` version as the renderer.
pub use wgpu;
