use std::{error::Error, sync::Arc};

use pwart::{
    backend::wgpu::{
        WgpuBackend, WgpuContext, WgpuTexture,
        wgpu::{self, CurrentSurfaceTexture},
    },
    gpu::hal::TextureFormat,
};
use winit::{dpi::PhysicalSize, event_loop::ActiveEventLoop, window::Window};

use super::{NextFrame, Surface};

pub struct WgpuSurface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    context: WgpuContext,
}

impl Surface for WgpuSurface {
    type Backend = WgpuBackend;
    type Frame = wgpu::SurfaceTexture;

    fn new(
        event_loop: &ActiveEventLoop,
        window: Arc<Window>,
        is_wide: bool,
    ) -> Result<Self, Box<dyn Error>> {
        if is_wide {
            // `wgpu` tells the system that such a window is linear.
            return Err("wide color only works with another backend".into());
        }
        let display = Box::new(event_loop.owned_display_handle());
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(display));
        let surface = instance.create_surface(window.clone())?;
        let context = pollster::block_on(WgpuContext::new(&instance, Some(&surface)))?;

        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&context.adapter, size.width.max(1), size.height.max(1))
            .ok_or("the adapter cannot present to this window")?;
        // The default is often an sRGB format, which would blend in linear space (D4).
        let capabilities = surface.get_capabilities(&context.adapter);
        config.format = capabilities
            .formats
            .into_iter()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            })
            .ok_or("the window supports no 8-bit Unorm format")?;
        // Speeds up blend modes that read what is below, where it is supported.
        config.usage |= capabilities.usages & wgpu::TextureUsages::COPY_SRC;
        surface.configure(&context.device, &config);
        Ok(Self {
            surface,
            config,
            context,
        })
    }

    fn backend(&self) -> WgpuBackend {
        self.context.backend()
    }

    fn format(&self) -> TextureFormat {
        match self.config.format {
            wgpu::TextureFormat::Rgba8Unorm => TextureFormat::Rgba8Unorm,
            _ => TextureFormat::Bgra8Unorm,
        }
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        self.config.width = size.width;
        self.config.height = size.height;
        self.surface.configure(&self.context.device, &self.config);
    }

    fn begin_frame(&mut self) -> Result<NextFrame<Self>, Box<dyn Error>> {
        Ok(match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(frame) | CurrentSurfaceTexture::Suboptimal(frame) => {
                let texture = WgpuTexture::from(frame.texture.clone());
                NextFrame::Ready(frame, texture)
            }
            CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.context.device, &self.config);
                NextFrame::Retry
            }
            CurrentSurfaceTexture::Timeout => NextFrame::Retry,
            CurrentSurfaceTexture::Occluded => NextFrame::Hidden,
            CurrentSurfaceTexture::Lost => return Err("the window surface was lost".into()),
            CurrentSurfaceTexture::Validation => {
                return Err("validation error while acquiring the frame".into());
            }
        })
    }

    fn present(&mut self, frame: wgpu::SurfaceTexture) {
        self.context.queue.present(frame);
    }
}
