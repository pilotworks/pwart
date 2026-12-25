//! Shows an HTML file, as a small step towards a browser: it reads HTML and CSS, decides
//! where everything goes, and draws it with pwart. No scripts, no links, no network.
//!
//! The steps are in the order in which they happen: `html`, `css`, `style`, `boxes`,
//! `layout` (with `inline` and `flex`), `paint`. `page` puts them together.

mod boxes;
mod css;
mod flex;
mod html;
mod inline;
mod layout;
mod page;
mod paint;
mod style;
mod text;

use std::{
    error::Error,
    path::{Path, PathBuf},
    sync::Arc,
};

use page::{Page, View};
use pwart::{
    Canvas, Color, Paint, Pixmap, Point, RRect, Rect,
    gpu::{
        OFFSCREEN_FORMAT, Offscreen, Renderer, RendererOptions, TileCache, TiledPicture,
        hal::Backend,
    },
};
use pwart_host::surface::{self, NextFrame, Surface};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{ElementState, KeyEvent, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{Key, NamedKey},
    window::{Window, WindowId},
};

const USAGE: &str = "usage: pwart_page [<file.html>] [--wgpu]
       pwart_page [<file.html>] --png <path> [--width <pixels>] [--scale <factor>] [--cpu]";

#[cfg(target_os = "macos")]
type DefaultSurface = surface::metal::MetalSurface;
#[cfg(not(target_os = "macos"))]
type DefaultSurface = surface::wgpu::WgpuSurface;

struct Options {
    file: PathBuf,
    png: Option<PathBuf>,
    width: f32,
    scale: f32,
    uses_cpu: bool,
    uses_wgpu: bool,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Option<Self> {
        let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("pages/example.html");
        let mut options = Self {
            file: example,
            png: None,
            width: 1000.0,
            scale: 2.0,
            uses_cpu: false,
            uses_wgpu: false,
        };
        let is_sane = |v: &f32| (0.1..=10_000.0).contains(v);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--png" => options.png = Some(args.next()?.into()),
                "--width" => options.width = args.next()?.parse().ok().filter(is_sane)?,
                "--scale" => options.scale = args.next()?.parse().ok().filter(is_sane)?,
                "--cpu" => options.uses_cpu = true,
                "--wgpu" => options.uses_wgpu = true,
                _ if arg.starts_with('-') => return None,
                _ => options.file = arg.into(),
            }
        }
        Some(options)
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let options = Options::parse(std::env::args().skip(1)).ok_or(USAGE)?;
    let page = Page::open(&options.file)?;
    if options.png.is_some() {
        return export(page, &options);
    }
    if options.uses_wgpu {
        run::<surface::wgpu::WgpuSurface>(page, options)
    } else {
        run::<DefaultSurface>(page, options)
    }
}

/// Writes an image of the whole page instead of opening a window.
fn export(mut page: Page, options: &Options) -> Result<(), Box<dyn Error>> {
    let scale = options.scale;
    let view = page.view((options.width, 600.0), scale);
    let (width, height) = (options.width * scale, (view.height * scale).ceil());
    let (width, height) = (width as u32, height as u32);
    let pixmap = if options.uses_cpu {
        pwart::raster::render(&view.picture, width, height, Some(view.background))
    } else {
        #[cfg(target_os = "macos")]
        let backend = surface::metal::backend()?;
        #[cfg(not(target_os = "macos"))]
        let backend = pwart::backend::wgpu::WgpuContext::headless()?.backend();
        snapshot(&backend, &view, width, height)?
    };
    pwart_testing::write_png(&pixmap, options.png.as_deref().ok_or(USAGE)?)?;
    Ok(())
}

fn snapshot<B: Backend>(
    backend: &B,
    view: &View,
    width: u32,
    height: u32,
) -> Result<Pixmap, Box<dyn Error>> {
    let options = RendererOptions::new(OFFSCREEN_FORMAT);
    let mut renderer = Renderer::new(backend.clone(), options)?;
    let target = Offscreen::new(backend, width, height)?;
    renderer.render(&view.picture, target.texture(), Some(view.background))?;
    Ok(target.read()?)
}

fn run<S: Surface>(page: Page, options: Options) -> Result<(), Box<dyn Error>> {
    let mut program = Program::<S> {
        page,
        options,
        window: None,
        error: None,
    };
    EventLoop::new()?.run_app(&mut program)?;
    program.error.map_or(Ok(()), Err)
}

struct Program<S: Surface> {
    page: Page,
    options: Options,
    window: Option<PageWindow<S>>,
    error: Option<Box<dyn Error>>,
}

struct PageWindow<S: Surface> {
    window: Arc<Window>,
    surface: S,
    renderer: Renderer<S::Backend>,
    cache: TileCache<S::Backend>,
    /// Missing after a change of the size.
    view: Option<View>,
    /// In layout pixels.
    scroll: f32,
}

impl<S: Surface> PageWindow<S> {
    fn new(event_loop: &ActiveEventLoop, title: &str) -> Result<Self, Box<dyn Error>> {
        let attributes = Window::default_attributes()
            .with_title(title)
            .with_inner_size(LogicalSize::new(1000, 700));
        let window = Arc::new(event_loop.create_window(attributes)?);
        let surface = S::new(event_loop, window.clone(), false)?;
        let options = RendererOptions::new(surface.format());
        Ok(Self {
            renderer: Renderer::new(surface.backend(), options)?,
            cache: TileCache::default(),
            window,
            surface,
            view: None,
            scroll: 0.0,
        })
    }

    /// In layout pixels.
    fn size(&self) -> (f32, f32) {
        let size = self.window.inner_size();
        let size = size.to_logical(self.window.scale_factor());
        (size.width, size.height)
    }

    fn scroll_to(&mut self, position: f32) {
        let content = self.view.as_ref().map_or(0.0, |view| view.height);
        let position = position.min(content - self.size().1).max(0.0);
        if position != self.scroll {
            self.scroll = position;
            self.window.request_redraw();
        }
    }

    fn draw(&mut self, page: &mut Page) -> Result<(), Box<dyn Error>> {
        let scale = self.window.scale_factor() as f32;
        let (width, height) = self.size();
        if self.view.is_none() {
            self.view = Some(page.view((width, height), scale));
            self.scroll_to(self.scroll);
        }
        let Some(view) = &self.view else {
            return Ok(());
        };
        let (frame, target) = match self.surface.begin_frame()? {
            NextFrame::Ready(frame, target) => (frame, target),
            NextFrame::Retry => {
                self.window.request_redraw();
                return Ok(());
            }
            NextFrame::Hidden => return Ok(()),
        };
        let content = TiledPicture {
            picture: &view.picture,
            area: Rect::from_xywh(0.0, 0.0, width * scale, height * scale),
            origin: Point::new(0.0, -self.scroll * scale),
            background: view.background,
        };
        // The background is opaque, except for pages that ask for something else.
        self.renderer
            .render_tiled(&mut self.cache, &content, &target, Some(Color::WHITE))?;
        if view.height > height {
            let mut canvas = Canvas::new();
            canvas.scale(scale, scale);
            let length = (height * height / view.height).max(24.0);
            let top = (height - length) * self.scroll / (view.height - height);
            let bar = Rect::from_xywh(width - 9.0, top + 2.0, 6.0, length - 4.0);
            let paint = Paint::solid(Color::new(0.5, 0.5, 0.5, 0.6));
            canvas.draw_rrect(&RRect::uniform(bar, 3.0), &paint);
            self.renderer.render(&canvas.finish(), &target, None)?;
        }
        self.window.pre_present_notify();
        self.surface.present(frame);
        Ok(())
    }
}

impl<S: Surface> Program<S> {
    fn key(&mut self, key: &Key) {
        let Some(window) = &mut self.window else {
            return;
        };
        let page_height = window.size().1 - 40.0;
        let scroll = window.scroll;
        match key {
            Key::Named(NamedKey::ArrowDown) => window.scroll_to(scroll + 40.0),
            Key::Named(NamedKey::ArrowUp) => window.scroll_to(scroll - 40.0),
            Key::Named(NamedKey::PageDown | NamedKey::Space) => {
                window.scroll_to(scroll + page_height);
            }
            Key::Named(NamedKey::PageUp) => window.scroll_to(scroll - page_height),
            Key::Named(NamedKey::Home) => window.scroll_to(0.0),
            Key::Named(NamedKey::End) => window.scroll_to(f32::MAX),
            Key::Character(c) if c.eq_ignore_ascii_case("r") => {
                // Keeps the old page if the file cannot be read right now.
                if let Ok(page) = Page::open(&self.options.file) {
                    self.page = page;
                    window.window.set_title(self.page.title());
                    window.view = None;
                    window.window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

impl<S: Surface> ApplicationHandler for Program<S> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        match PageWindow::new(event_loop, self.page.title()) {
            Ok(window) => self.window = Some(window),
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(window) = &mut self.window else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                if let Err(e) = window.draw(&mut self.page) {
                    self.error = Some(e);
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                window.surface.resize(size);
                window.view = None;
                window.window.request_redraw();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let scale = window.window.scale_factor();
                let distance = match delta {
                    MouseScrollDelta::PixelDelta(p) => p.to_logical::<f32>(scale).y,
                    MouseScrollDelta::LineDelta(_, y) => 40.0 * y,
                };
                window.scroll_to(window.scroll - distance);
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key,
                        state: ElementState::Pressed,
                        ..
                    },
                ..
            } => self.key(&logical_key),
            _ => {}
        }
    }
}
