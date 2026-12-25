//! Public entry point of pwart.
//!
//! [`gpu::Renderer`] draws with any graphics API that implements
//! [`gpu::hal::Backend`]. Those that come with pwart are in [`backend`], each one behind
//! a feature.

pub use pwart_core::*;
pub use pwart_gpu as gpu;
pub use pwart_raster as raster;
pub use pwart_text as text;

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
