//! A window with a long list to scroll, using `winit` and `wgpu`. Works on macOS, Linux and
//! Windows. This is everything that a program has to do itself.
//!
//! `cargo run --release -p pwart --example window`

use std::{error::Error, sync::Arc};

use pwart::{
    Canvas, Color, Paint, Picture, Point, RRect, Rect,
    backend::wgpu::{WgpuBackend, WgpuContext, WgpuTexture, wgpu},
    gpu::{Renderer, RendererOptions, TileCache, TiledPicture, hal::TextureFormat},
    text::{FontFace, ShapeOptions},
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    window::{Window, WindowId},
};

const BACKGROUND: Color = Color::new(0.95, 0.96, 0.97, 1.0);
const ROWS: usize = 1000;
/// In logical pixels, which the scale of the screen turns into real ones.
const ROW_HEIGHT: f32 = 56.0;

fn main() -> Result<(), Box<dyn Error>> {
    let face = FontFace::from_bytes(ttf_noto_sans::REGULAR, 0)?;
    let mut app = App { face, view: None };
    EventLoop::new()?.run_app(&mut app)?;
    Ok(())
}

struct App {
    face: FontFace,
    /// Windows can only be created once the event loop runs.
    view: Option<View>,
}

struct View {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    context: WgpuContext,
    renderer: Renderer<WgpuBackend>,
    /// Finished parts of the list. Scrolling then hardly draws anything.
    cache: TileCache<WgpuBackend>,
    list: Picture,
    /// In real pixels.
    scroll: f32,
}

impl View {
    fn new(event_loop: &ActiveEventLoop, face: &FontFace) -> Result<Self, Box<dyn Error>> {
        let attributes = Window::default_attributes()
            .with_title("pwart")
            .with_inner_size(LogicalSize::new(480, 640));
        let window = Arc::new(event_loop.create_window(attributes)?);

        let display = Box::new(event_loop.owned_display_handle());
        let descriptor = wgpu::InstanceDescriptor::new_with_display_handle(display);
        let instance = wgpu::Instance::new(descriptor);
        let surface = instance.create_surface(window.clone())?;
        let context = pollster::block_on(WgpuContext::new(&instance, Some(&surface)))?;

        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&context.adapter, size.width.max(1), size.height.max(1))
            .ok_or("the GPU cannot show anything in this window")?;
        // The default is often an sRGB format, which pwart refuses: hardware would blend
        // in another way than everyone expects.
        config.format = config.format.remove_srgb_suffix();
        surface.configure(&context.device, &config);

        let format = match config.format {
            wgpu::TextureFormat::Rgba8Unorm => TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Bgra8Unorm => TextureFormat::Bgra8Unorm,
            other => return Err(format!("this example cannot use {other:?}").into()),
        };
        Ok(Self {
            renderer: Renderer::new(context.backend(), RendererOptions::new(format))?,
            cache: TileCache::new(),
            list: list(face, window.scale_factor() as f32, size.width as f32),
            scroll: 0.0,
            window,
            surface,
            config,
            context,
        })
    }

    fn resize(&mut self, face: &FontFace, width: u32, height: u32) {
        (self.config.width, self.config.height) = (width.max(1), height.max(1));
        self.surface.configure(&self.context.device, &self.config);
        self.list = list(face, self.window.scale_factor() as f32, width as f32);
        self.window.request_redraw();
    }

    fn scroll_by(&mut self, pixels: f32) {
        let whole = ROWS as f32 * ROW_HEIGHT * self.window.scale_factor() as f32;
        let last = (whole - self.config.height as f32).max(0.0);
        self.scroll = (self.scroll + pixels).clamp(0.0, last);
        self.window.request_redraw();
    }

    fn draw(&mut self) -> Result<(), Box<dyn Error>> {
        use wgpu::CurrentSurfaceTexture::{Occluded, Outdated, Suboptimal, Success, Timeout};
        let frame = match self.surface.get_current_texture() {
            Success(frame) | Suboptimal(frame) => frame,
            // The system asks again once the window is visible.
            Occluded => return Ok(()),
            Outdated | Timeout => {
                self.surface.configure(&self.context.device, &self.config);
                self.window.request_redraw();
                return Ok(());
            }
            other => return Err(format!("no image to draw into: {other:?}").into()),
        };
        let content = TiledPicture {
            picture: &self.list,
            area: Rect::from_xywh(
                0.0,
                0.0,
                self.config.width as f32,
                self.config.height as f32,
            ),
            // Scrolling changes nothing but this.
            origin: Point::new(0.0, -self.scroll),
            background: BACKGROUND,
        };
        let target = WgpuTexture::from(frame.texture.clone());
        self.renderer
            .render_tiled(&mut self.cache, &content, &target, Some(BACKGROUND))?;
        self.window.pre_present_notify();
        self.context.queue.present(frame);
        Ok(())
    }
}

/// Records all rows at once, in real pixels. Only visible ones are ever drawn.
fn list(face: &FontFace, scale: f32, width: f32) -> Picture {
    let mut canvas = Canvas::new();
    canvas.scale(scale, scale);
    let width = width / scale;
    let ink = Paint::solid(Color::from_rgba8(0x1f, 0x29, 0x37, 0xff));
    for row in 0..ROWS {
        let y = row as f32 * ROW_HEIGHT;
        let card = Rect::from_ltrb(12.0, y + 6.0, width - 12.0, y + ROW_HEIGHT);
        canvas.draw_rrect(&RRect::uniform(card, 10.0), &Paint::solid(Color::WHITE));
        let hue = row as f32 * 0.4;
        let color = Color::new(0.5 + 0.4 * hue.sin(), 0.5 + 0.4 * hue.cos(), 0.8, 1.0);
        canvas.draw_circle(Point::new(40.0, y + 31.0), 12.0, &Paint::solid(color));
        let text = format!("Dòng số {}", row + 1);
        if let Ok(line) = face.shape(&text, 16.0, &ShapeOptions::default()) {
            canvas.draw_glyphs(&line.run, Point::new(66.0, y + 37.0), &ink);
        }
    }
    canvas.finish()
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.view.is_none() {
            match View::new(event_loop, &self.face) {
                Ok(view) => self.view = Some(view),
                Err(error) => {
                    eprintln!("{error}");
                    event_loop.exit();
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(view) = &mut self.view else { return };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => view.resize(&self.face, size.width, size.height),
            WindowEvent::MouseWheel { delta, .. } => view.scroll_by(match delta {
                MouseScrollDelta::PixelDelta(delta) => -delta.y as f32,
                MouseScrollDelta::LineDelta(_, lines) => -lines * ROW_HEIGHT,
            }),
            WindowEvent::RedrawRequested => {
                if let Err(error) = view.draw() {
                    eprintln!("{error}");
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }
}
