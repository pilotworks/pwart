use std::{error::Error, sync::Arc, time::Instant};

use pwart::{
    Affine,
    gpu::{Renderer, RendererOptions, TileCache, hal::Texture},
};
use pwart_host::surface::{NextFrame, Surface};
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

pub fn run<S: Surface>(content: Content, is_wide: bool) -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoop::new()?;
    let mut app = App::<S> {
        content,
        is_wide,
        state: None,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

struct App<S: Surface> {
    content: Content,
    is_wide: bool,
    state: Option<WindowState<S>>,
    /// `ApplicationHandler` callbacks cannot return errors, so keep it for `run`.
    error: Option<Box<dyn Error>>,
}

impl<S: Surface> App<S> {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: Box<dyn Error>) {
        self.error = Some(error);
        event_loop.exit();
    }
}

impl<S: Surface> ApplicationHandler for App<S> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let size = match self.content {
            // As wide as the page is meant to be.
            Content::Page(_) => LogicalSize::new(1512, 900),
            _ => LogicalSize::new(scenes::WIDTH * 2, scenes::HEIGHT * 2),
        };
        match WindowState::new(event_loop, size, self.is_wide) {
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

struct WindowState<S: Surface> {
    window: Arc<Window>,
    surface: S,
    renderer: Renderer<S::Backend>,
    /// For the page.
    cache: TileCache<S::Backend>,
}

impl<S: Surface> WindowState<S> {
    fn new(
        event_loop: &ActiveEventLoop,
        size: LogicalSize<u32>,
        is_wide: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let attributes = Window::default_attributes().with_inner_size(size);
        let window = Arc::new(event_loop.create_window(attributes)?);
        let surface = S::new(event_loop, window.clone(), is_wide)?;
        let options = RendererOptions {
            target_format: surface.format(),
        };
        let renderer = Renderer::new(surface.backend(), options)?;
        window.request_redraw();
        Ok(Self {
            window,
            surface,
            renderer,
            cache: TileCache::new(),
        })
    }

    fn set_title(&self, name: &str) {
        self.window.set_title(&format!(
            "pwart: {name} (left/right to switch, Esc to quit)"
        ));
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        // A minimized window can report a zero size, which cannot be drawn.
        if size.width == 0 || size.height == 0 {
            return;
        }
        self.surface.resize(size);
        self.window.request_redraw();
    }

    fn draw(&mut self, content: &mut Content) -> Result<(), Box<dyn Error>> {
        let (frame, target) = match self.surface.begin_frame()? {
            NextFrame::Ready(frame, target) => (frame, target),
            NextFrame::Retry => {
                self.window.request_redraw();
                return Ok(());
            }
            NextFrame::Hidden => return Ok(()),
        };
        if let Content::Page(page) = content {
            page.draw(&mut self.renderer, &mut self.cache, &target)?;
        } else {
            // Fit the scene to the window, keeping its proportions. The window size is
            // in physical pixels, so this includes the DPI scale.
            let scale = (target.width() as f32 / scenes::WIDTH as f32)
                .min(target.height() as f32 / scenes::HEIGHT as f32);
            let picture = content.picture(Affine::scale(scale, scale));
            self.renderer
                .render(&picture, &target, Some(scenes::BACKGROUND))?;
        }
        self.window.pre_present_notify();
        self.surface.present(frame);
        Ok(())
    }
}
