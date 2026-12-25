use std::{error::Error, sync::Arc, time::Instant};

use pwart::{
    Affine,
    gpu::{
        GpuContext, Renderer, RendererOptions,
        wgpu::{self, CurrentSurfaceTexture},
    },
};
use pwart_testing::scenes;
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalSize},
    event::{ElementState, KeyEvent, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key, NamedKey},
    window::{Window, WindowId},
};

use crate::Content;

pub fn run(content: Content) -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoop::new()?;
    let mut app = App {
        content,
        state: None,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

struct App {
    content: Content,
    state: Option<WindowState>,
    /// `ApplicationHandler` callbacks cannot return errors, so keep it for `run`.
    error: Option<Box<dyn Error>>,
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: Box<dyn Error>) {
        self.error = Some(error);
        event_loop.exit();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let size = match self.content {
            // As wide as the page is meant to be.
            Content::Page(_) => LogicalSize::new(1512, 900),
            _ => LogicalSize::new(scenes::WIDTH * 2, scenes::HEIGHT * 2),
        };
        match WindowState::new(event_loop, size) {
            Ok(state) => {
                state.set_title(self.content.name());
                self.state = Some(state);
            }
            Err(e) => self.fail(event_loop, e),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(state) = &mut self.state else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            // A DPI change is followed by `Resized`, so it needs no handling here.
            WindowEvent::Resized(size) => state.resize(size),
            WindowEvent::RedrawRequested => {
                if let Err(e) = state.draw(&mut self.content) {
                    return self.fail(event_loop, e);
                }
                if let Content::Page(page) = &mut self.content
                    && page.is_testing()
                {
                    if let Some(result) = page.frame_done() {
                        println!("{result}");
                        return event_loop.exit();
                    }
                    state.window.request_redraw();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if let Content::Page(page) = &mut self.content {
                    page.scroll_by(match delta {
                        MouseScrollDelta::PixelDelta(p) => -p.y as f32,
                        MouseScrollDelta::LineDelta(_, y) => -80.0 * y,
                    });
                    state.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key,
                        state: ElementState::Pressed,
                        ..
                    },
                ..
            } => {
                let step = match logical_key {
                    Key::Named(NamedKey::Escape) => return event_loop.exit(),
                    Key::Named(NamedKey::ArrowRight) => 1,
                    Key::Named(NamedKey::ArrowLeft) => scenes::ALL.len() - 1,
                    _ => return,
                };
                let current = match self.content {
                    Content::Scene(index) => index,
                    Content::Text(_) | Content::Page(_) => 0,
                };
                self.content = Content::Scene((current + step) % scenes::ALL.len());
                state.set_title(self.content.name());
                state.window.request_redraw();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(state), Content::Page(page)) = (&self.state, &mut self.content) else {
            return event_loop.set_control_flow(ControlFlow::Wait);
        };
        if page.is_testing() {
            return;
        }
        if Instant::now() >= page.next_blink() {
            page.blink();
            state.window.request_redraw();
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(page.next_blink()));
    }
}

struct WindowState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: GpuContext,
    renderer: Renderer,
}

impl WindowState {
    fn new(event_loop: &ActiveEventLoop, size: LogicalSize<u32>) -> Result<Self, Box<dyn Error>> {
        let attributes = Window::default_attributes().with_inner_size(size);
        let window = Arc::new(event_loop.create_window(attributes)?);

        let display = Box::new(event_loop.owned_display_handle());
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(display));
        let surface = instance.create_surface(window.clone())?;
        let gpu = pollster::block_on(GpuContext::new(&instance, Some(&surface)))?;

        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&gpu.adapter, size.width.max(1), size.height.max(1))
            .ok_or("the adapter cannot present to this window")?;
        // The default is often an sRGB format, which would blend in linear space (D4).
        config.format = surface
            .get_capabilities(&gpu.adapter)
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
        let copyable = wgpu::TextureUsages::COPY_SRC;
        config.usage |= surface.get_capabilities(&gpu.adapter).usages & copyable;
        surface.configure(&gpu.device, &config);

        let options = RendererOptions {
            target_format: config.format,
        };
        let renderer = Renderer::new(&gpu.device, &gpu.queue, options)?;
        window.request_redraw();
        Ok(Self {
            window,
            surface,
            config,
            gpu,
            renderer,
        })
    }

    fn set_title(&self, name: &str) {
        self.window.set_title(&format!(
            "pwart: {name} (left/right to switch, Esc to quit)"
        ));
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        // A minimized window can report a zero size, which cannot be configured.
        if size.width == 0 || size.height == 0 {
            return;
        }
        self.config.width = size.width;
        self.config.height = size.height;
        self.surface.configure(&self.gpu.device, &self.config);
        self.window.request_redraw();
    }

    fn draw(&mut self, content: &mut Content) -> Result<(), Box<dyn Error>> {
        let frame = match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(frame) | CurrentSurfaceTexture::Suboptimal(frame) => {
                frame
            }
            CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.gpu.device, &self.config);
                self.window.request_redraw();
                return Ok(());
            }
            CurrentSurfaceTexture::Timeout => {
                self.window.request_redraw();
                return Ok(());
            }
            // The system asks for a redraw once the window is visible again.
            CurrentSurfaceTexture::Occluded => return Ok(()),
            CurrentSurfaceTexture::Lost => return Err("the window surface was lost".into()),
            CurrentSurfaceTexture::Validation => {
                return Err("validation error while acquiring the frame".into());
            }
        };
        let view = frame.texture.create_view(&Default::default());
        if let Content::Page(page) = content {
            page.draw(&mut self.renderer, &view)?;
        } else {
            // Fit the scene to the window, keeping its proportions. The window size is
            // in physical pixels, so this includes the DPI scale.
            let scale = (self.config.width as f32 / scenes::WIDTH as f32)
                .min(self.config.height as f32 / scenes::HEIGHT as f32);
            let picture = content.picture(Affine::scale(scale, scale));
            self.renderer
                .render(&picture, &view, Some(scenes::BACKGROUND))?;
        }
        self.window.pre_present_notify();
        self.gpu.queue.present(frame);
        Ok(())
    }
}
