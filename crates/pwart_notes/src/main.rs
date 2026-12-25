//! A small program for notes. Its purpose is to use pwart like any other program would,
//! through the public API, and to notice what is missing. Notes are not saved.

mod app;
mod layout;

use std::{
    error::Error,
    sync::Arc,
    time::{Duration, Instant},
};

use app::{App, Caches, Key, Note};
use pwart::{
    Point,
    gpu::{OFFSCREEN_FORMAT, Offscreen, Renderer, RendererOptions, hal::Backend},
};
use pwart_host::surface::{self, NextFrame, Surface};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalPosition, LogicalSize},
    event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key as WindowKey, ModifiersState, NamedKey},
    window::{CursorIcon, Window, WindowId},
};

const BLINK: Duration = Duration::from_millis(530);

fn main() -> Result<(), Box<dyn Error>> {
    let mut app = App::new(examples());
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--typing-test"] => typing_test(app),
        ["--png", path] => export(app, path),
        ["--png", path, "--dark"] => {
            // Something of everything: dark, scrolled, and with a selection.
            app.pointer_moved(Point::new(250.0, 30.0));
            app.pressed(false);
            app.pointer_moved(Point::new(500.0, 300.0));
            (0..12).for_each(|_| app.key(Key::Down, false));
            (0..3).for_each(|_| app.key(Key::Down, true));
            app.scroll(60.0);
            export(app, path)
        }
        ["--wgpu"] => run::<surface::wgpu::WgpuSurface>(app),
        #[cfg(target_os = "macos")]
        [] => run::<surface::metal::MetalSurface>(app),
        #[cfg(not(target_os = "macos"))]
        [] => run::<surface::wgpu::WgpuSurface>(app),
        _ => Err("usage: pwart_notes [--wgpu | --typing-test | --png <path> [--dark]]".into()),
    }
}

fn run<S: Surface>(app: App) -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoop::new()?;
    let mut program = Program::<S> {
        app,
        view: None,
        modifiers: ModifiersState::empty(),
        clipboard: String::new(),
        next_blink: Instant::now() + BLINK,
        error: None,
    };
    event_loop.run_app(&mut program)?;
    program.error.map_or(Ok(()), Err)
}

struct Program<S: Surface> {
    app: App,
    view: Option<View<S>>,
    modifiers: ModifiersState,
    /// Only within this program.
    clipboard: String,
    next_blink: Instant,
    error: Option<Box<dyn Error>>,
}

struct View<S: Surface> {
    window: Arc<Window>,
    surface: S,
    renderer: Renderer<S::Backend>,
    caches: Caches<S::Backend>,
}

impl<S: Surface> View<S> {
    fn new(event_loop: &ActiveEventLoop) -> Result<Self, Box<dyn Error>> {
        let attributes = Window::default_attributes()
            .with_title("pwart: Ghi chú")
            .with_inner_size(LogicalSize::new(1000, 680));
        let window = Arc::new(event_loop.create_window(attributes)?);
        window.set_ime_allowed(true);
        let surface = S::new(event_loop, window.clone(), false)?;
        let options = RendererOptions {
            target_format: surface.format(),
        };
        Ok(Self {
            renderer: Renderer::new(surface.backend(), options)?,
            caches: Caches::default(),
            window,
            surface,
        })
    }

    fn draw(&mut self, app: &mut App) -> Result<(), Box<dyn Error>> {
        let (frame, target) = match self.surface.begin_frame()? {
            NextFrame::Ready(frame, target) => (frame, target),
            NextFrame::Retry => {
                self.window.request_redraw();
                return Ok(());
            }
            NextFrame::Hidden => return Ok(()),
        };
        let scale = self.window.scale_factor() as f32;
        app.draw(&mut self.renderer, &mut self.caches, &target, scale)?;
        self.window.pre_present_notify();
        self.surface.present(frame);
        let cursor = app.cursor_rect();
        self.window.set_ime_cursor_area(
            LogicalPosition::new(cursor.left, cursor.top),
            LogicalSize::new(cursor.width(), cursor.height()),
        );
        Ok(())
    }
}

impl<S: Surface> Program<S> {
    /// Returns whether something has to be drawn.
    fn key(&mut self, key: &WindowKey, text: Option<&str>) -> bool {
        let shift = self.modifiers.shift_key();
        // The usual key for shortcuts on macOS, and on everything else.
        let is_command = self.modifiers.super_key() || self.modifiers.control_key();
        match key {
            WindowKey::Character(c) if is_command => match c.as_str() {
                "a" => self.app.select_all(),
                "c" => self.clipboard = self.app.selected_text().to_string(),
                "x" => {
                    self.clipboard = self.app.selected_text().to_string();
                    self.app.typed("");
                }
                "v" => self.app.typed(&self.clipboard),
                _ => return false,
            },
            WindowKey::Named(NamedKey::Enter) => self.app.typed("\n"),
            WindowKey::Named(named) => {
                let key = match named {
                    NamedKey::ArrowLeft if is_command => Key::Home,
                    NamedKey::ArrowRight if is_command => Key::End,
                    NamedKey::ArrowLeft => Key::Left,
                    NamedKey::ArrowRight => Key::Right,
                    NamedKey::ArrowUp => Key::Up,
                    NamedKey::ArrowDown => Key::Down,
                    NamedKey::Home => Key::Home,
                    NamedKey::End => Key::End,
                    NamedKey::Backspace => Key::Backspace,
                    NamedKey::Delete => Key::Delete,
                    NamedKey::Space => {
                        self.app.typed(" ");
                        return true;
                    }
                    _ => return false,
                };
                self.app.key(key, shift);
            }
            _ => match text {
                Some(text) if !is_command => self.app.typed(text),
                _ => return false,
            },
        }
        true
    }
}

impl<S: Surface> ApplicationHandler for Program<S> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.view.is_some() {
            return;
        }
        match View::new(event_loop) {
            Ok(view) => self.view = Some(view),
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(view) = &mut self.view else {
            return;
        };
        let window = view.window.clone();
        let scale = window.scale_factor();
        let needs_drawing = match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
                false
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = view.draw(&mut self.app) {
                    self.error = Some(e);
                    event_loop.exit();
                }
                false
            }
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                view.surface.resize(size);
                let size = size.to_logical::<f32>(scale);
                self.app.resize(size.width, size.height);
                true
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                false
            }
            WindowEvent::CursorMoved { position, .. } => {
                let position = position.to_logical::<f32>(scale);
                let changed = self.app.pointer_moved(Point::new(position.x, position.y));
                window.set_cursor(if self.app.is_over_text() {
                    CursorIcon::Text
                } else {
                    CursorIcon::Default
                });
                changed
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => self.app.pressed(self.modifiers.shift_key()),
                ElementState::Released => {
                    self.app.released();
                    false
                }
            },
            WindowEvent::MouseWheel { delta, .. } => self.app.scroll(match delta {
                MouseScrollDelta::PixelDelta(p) => -p.to_logical::<f32>(scale).y,
                MouseScrollDelta::LineDelta(_, y) => -40.0 * y,
            }),
            WindowEvent::Ime(Ime::Preedit(text, _)) => {
                self.app.composing(&text);
                true
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                self.app.typed(&text);
                true
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key,
                        text,
                        state: ElementState::Pressed,
                        ..
                    },
                ..
            } => self.key(&logical_key, text.as_deref()),
            _ => false,
        };
        if needs_drawing {
            self.next_blink = Instant::now() + BLINK;
            window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(view) = &self.view
            && Instant::now() >= self.next_blink
        {
            self.app.blink();
            self.next_blink = Instant::now() + BLINK;
            view.window.request_redraw();
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_blink));
    }
}

/// Types into a long note, without a window, and tells how long a key press takes.
fn typing_test(mut app: App) -> Result<(), Box<dyn Error>> {
    let backend = default_backend()?;
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(backend.clone(), options)?;
    let mut caches = Caches::default();
    let target = Offscreen::new(&backend, 2000, 1360)?;
    app.select_all();
    app.typed(&"Một đoạn văn dài để thử, gồm nhiều chữ khác nhau. ".repeat(400));
    let mut times = Vec::new();
    for i in 0..300 {
        let started = Instant::now();
        app.typed(if i % 6 == 5 { " " } else { "a" });
        app.draw(&mut renderer, &mut caches, target.texture(), 2.0)?;
        times.push(started.elapsed().as_secs_f64() * 1e3);
        backend.wait();
    }
    times[..20].fill(0.0);
    times.sort_by(f64::total_cmp);
    println!("median {:.2} ms, worst {:.2} ms", times[160], times[299]);
    Ok(())
}

#[cfg(target_os = "macos")]
fn default_backend() -> Result<impl Backend, Box<dyn Error>> {
    surface::metal::backend()
}

#[cfg(not(target_os = "macos"))]
fn default_backend() -> Result<impl Backend, Box<dyn Error>> {
    Ok(pwart::backend::wgpu::WgpuContext::headless()?.backend())
}

/// Writes an image instead of opening a window.
fn export(mut app: App, path: &str) -> Result<(), Box<dyn Error>> {
    let backend = default_backend()?;
    let pixmap = snapshot(&backend, &mut app, 2.0)?;
    pwart_testing::write_png(&pixmap, path.as_ref())?;
    Ok(())
}

fn snapshot<B: Backend>(
    backend: &B,
    app: &mut App,
    scale: f32,
) -> Result<pwart::Pixmap, Box<dyn Error>> {
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(backend.clone(), options)?;
    let size = |v: f32| (v * scale) as u32;
    let target = Offscreen::new(backend, size(1000.0), size(680.0))?;
    app.draw(
        &mut renderer,
        &mut Caches::default(),
        target.texture(),
        scale,
    )?;
    Ok(target.read()?)
}

fn examples() -> Vec<Note> {
    let note = |title: &str, body: &str| Note {
        title: title.into(),
        body: body.into(),
    };
    let mut notes = vec![
        note(
            "Kế hoạch cuối tuần ở Đà Nẵng",
            "Sáng thứ bảy ra biển Mỹ Khê sớm để ngắm bình minh, sau đó ăn mì Quảng ở quán quen \
             gần chợ Cồn. 🌅\n\nCần mang theo:\n- máy ảnh và pin dự phòng\n- kem chống nắng\n\
             - áo khoác mỏng cho buổi tối\n\nChủ nhật đi bán đảo Sơn Trà. Đường lên đỉnh Bàn Cờ \
             khá dốc, nhớ kiểm tra phanh xe trước khi đi.\n\nWords in English wrap the same way, \
             and so does العربية in the fallback font of the system. 日本語も表示できます。",
        ),
        note(
            "Ý tưởng cho pwart",
            "Rasterize path bằng compute shader.\nThử chia path thành các ô nhỏ.",
        ),
    ];
    for i in 3..60 {
        let body = format!("Nội dung của ghi chú số {i}. ").repeat(30);
        notes.push(note(&format!("Ghi chú số {i}"), &body));
    }
    notes
}
