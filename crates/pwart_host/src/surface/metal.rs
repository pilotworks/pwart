use std::{error::Error, sync::Arc};

use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_core_foundation::CGSize;
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceExtendedSRGB, kCGColorSpaceSRGB};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use pwart::{
    backend::metal::{MetalBackend, MetalTexture, objc2_metal::MTLPixelFormat},
    gpu::hal::TextureFormat,
};
use winit::{
    dpi::PhysicalSize,
    event_loop::ActiveEventLoop,
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};

use super::{NextFrame, Surface};

pub fn backend() -> Result<MetalBackend, Box<dyn Error>> {
    Ok(MetalBackend::system_default().ok_or("there is no GPU with Metal")?)
}

pub struct MetalSurface {
    layer: Retained<CAMetalLayer>,
    backend: MetalBackend,
    /// The layer is part of its view.
    window: Arc<Window>,
    is_wide: bool,
}

impl Surface for MetalSurface {
    type Backend = MetalBackend;
    type Frame = Retained<ProtocolObject<dyn CAMetalDrawable>>;

    fn new(
        _: &ActiveEventLoop,
        window: Arc<Window>,
        is_wide: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let RawWindowHandle::AppKit(handle) = window.window_handle()?.as_raw() else {
            return Err("this is not a window of macOS".into());
        };
        // SAFETY: The view belongs to the window, which is alive, and this is the main
        // thread, because the event loop runs nowhere else.
        let layer = unsafe { raw_window_metal::Layer::from_ns_view(handle.ns_view) };
        // SAFETY: `into_raw` gives away a reference to a `CAMetalLayer`.
        let layer = unsafe { Retained::from_raw(layer.into_raw().cast().as_ptr()) };
        let layer: Retained<CAMetalLayer> = layer.ok_or("the window has no layer")?;
        let backend = backend()?;
        layer.setDevice(Some(backend.device()));
        // Without a color space, the numbers would mean the colors of this screen, and look
        // too saturated on most.
        // SAFETY: These are constants of the system.
        let (srgb, extended) = unsafe { (kCGColorSpaceSRGB, kCGColorSpaceExtendedSRGB) };
        let space = CGColorSpace::with_name(Some(if is_wide { extended } else { srgb }));
        layer.setColorspace(space.as_deref());
        layer.setPixelFormat(if is_wide {
            MTLPixelFormat::RGBA16Float
        } else {
            MTLPixelFormat::BGRA8Unorm
        });
        layer.setWantsExtendedDynamicRangeContent(is_wide);
        // Speeds up blend modes that read what is below.
        layer.setFramebufferOnly(false);
        let mut surface = Self {
            layer,
            backend,
            window,
            is_wide,
        };
        surface.resize(surface.window.inner_size());
        Ok(surface)
    }

    fn backend(&self) -> MetalBackend {
        self.backend.clone()
    }

    fn format(&self) -> TextureFormat {
        if self.is_wide {
            TextureFormat::Rgba16Float
        } else {
            TextureFormat::Bgra8Unorm
        }
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        self.layer.setDrawableSize(CGSize {
            width: f64::from(size.width.max(1)),
            height: f64::from(size.height.max(1)),
        });
    }

    fn begin_frame(&mut self) -> Result<NextFrame<Self>, Box<dyn Error>> {
        if self.window.is_minimized() == Some(true) {
            return Ok(NextFrame::Hidden);
        }
        // Waits until the display has shown an earlier frame.
        Ok(autoreleasepool(|_| match self.layer.nextDrawable() {
            Some(drawable) => {
                let texture = MetalTexture::from(drawable.texture());
                NextFrame::Ready(drawable, texture)
            }
            None => NextFrame::Retry,
        }))
    }

    fn present(&mut self, frame: Self::Frame) {
        self.backend.present(ProtocolObject::from_ref(&*frame));
    }
}
