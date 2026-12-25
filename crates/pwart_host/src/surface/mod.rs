//! Images to draw into, from a window. Every graphics API does that in its own way, so
//! each backend needs a bit of code here.

#[cfg(target_os = "macos")]
pub mod metal;
pub mod wgpu;

use std::{error::Error, sync::Arc};

use pwart::gpu::hal::{Backend, TextureFormat};
use winit::{dpi::PhysicalSize, event_loop::ActiveEventLoop, window::Window};

/// What a window shows.
pub trait Surface: Sized {
    type Backend: Backend;
    /// The image that is being drawn.
    type Frame;

    /// `is_wide` asks for colors outside of sRGB, if the screen has them.
    fn new(
        event_loop: &ActiveEventLoop,
        window: Arc<Window>,
        is_wide: bool,
    ) -> Result<Self, Box<dyn Error>>;

    fn backend(&self) -> Self::Backend;

    fn format(&self) -> TextureFormat;

    /// Neither width nor height is zero.
    fn resize(&mut self, size: PhysicalSize<u32>);

    fn begin_frame(&mut self) -> Result<NextFrame<Self>, Box<dyn Error>>;

    fn present(&mut self, frame: Self::Frame);
}

pub enum NextFrame<S: Surface> {
    Ready(S::Frame, <S::Backend as Backend>::Texture),
    /// Try again right away.
    Retry,
    /// The window is not visible. The system asks for a frame once it is.
    Hidden,
}
