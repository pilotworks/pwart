//! pwart in a browser: shows the test scenes and a long page, and compares every scene
//! with the CPU renderer. `page/index.html` is the other half.
//!
//! `./crates/pwart_web/build.sh` makes everything.
#![cfg(target_arch = "wasm32")]
#![forbid(unsafe_code)]

use std::{
    cell::RefCell,
    fmt::Display,
    sync::{Arc, Mutex, PoisonError},
};

use pwart::gpu::hal::Backend as _;
use pwart::{
    Affine, Color, Picture, Pixmap, Point, Rect,
    backend::wgpu::{WgpuBackend, WgpuContext, WgpuTexture, wgpu},
    gpu::{
        OFFSCREEN_FORMAT, Offscreen, Renderer, RendererOptions, TileCache, TiledPicture,
        hal::TextureFormat,
    },
};
use pwart_testing::{
    difference,
    page::{PAGE_WIDTH, Page},
    scenes,
};
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

/// Everything for one canvas.
#[wasm_bindgen]
pub struct App {
    canvas: HtmlCanvasElement,
    context: WgpuContext,
    surface: wgpu::Surface<'static>,
    config: RefCell<wgpu::SurfaceConfiguration>,
    window: RefCell<Renderer<WgpuBackend>>,
    /// Draws into textures that can be read.
    offscreen: RefCell<Renderer<WgpuBackend>>,
    page: RefCell<ScrollingPage>,
    /// What WebGPU complained about. It does so some time after the mistake.
    complaints: Arc<Mutex<Vec<String>>>,
}

struct ScrollingPage {
    page: Page,
    picture: Picture,
    cache: TileCache<WgpuBackend>,
}

#[wasm_bindgen]
impl App {
    pub async fn create(canvas: HtmlCanvasElement) -> Result<App, JsError> {
        std::panic::set_hook(Box::new(|info| {
            web_sys::console::error_1(&info.to_string().into());
        }));
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let target = wgpu::SurfaceTarget::Canvas(canvas.clone());
        let surface = instance.create_surface(target).map_err(js)?;
        let context = WgpuContext::new(&instance, Some(&surface))
            .await
            .map_err(js)?;
        let complaints = Arc::new(Mutex::new(Vec::new()));
        let list = complaints.clone();
        context.device.on_uncaptured_error(Arc::new(move |error| {
            web_sys::console::error_1(&error.to_string().into());
            let mut list = list.lock().unwrap_or_else(PoisonError::into_inner);
            list.push(error.to_string());
        }));

        let (width, height) = (canvas.width().max(1), canvas.height().max(1));
        let mut config = surface
            .get_default_config(&context.adapter, width, height)
            .ok_or_else(|| JsError::new("the adapter cannot show anything on this canvas"))?;
        // Not an sRGB format, which would blend in linear space (D4).
        let capabilities = surface.get_capabilities(&context.adapter);
        let is_usable = |f: &wgpu::TextureFormat| {
            use wgpu::TextureFormat::{Bgra8Unorm, Rgba8Unorm};
            matches!(f, Bgra8Unorm | Rgba8Unorm)
        };
        config.format = capabilities
            .formats
            .into_iter()
            .find(is_usable)
            .ok_or_else(|| JsError::new("the canvas supports no 8-bit Unorm format"))?;
        config.usage |= capabilities.usages & wgpu::TextureUsages::COPY_SRC;
        surface.configure(&context.device, &config);

        let renderer = |target_format| {
            Renderer::new(context.backend(), RendererOptions::new(target_format)).map_err(js)
        };
        let window = renderer(match config.format {
            wgpu::TextureFormat::Rgba8Unorm => TextureFormat::Rgba8Unorm,
            _ => TextureFormat::Bgra8Unorm,
        })?;
        let offscreen = renderer(OFFSCREEN_FORMAT)?;
        let page = Page {
            cards: 200,
            scale: 1.0,
            cursor: false,
        };
        Ok(App {
            window: RefCell::new(window),
            offscreen: RefCell::new(offscreen),
            page: RefCell::new(ScrollingPage {
                picture: page.picture(),
                page,
                cache: TileCache::new(),
            }),
            config: RefCell::new(config),
            canvas,
            context,
            surface,
            complaints,
        })
    }

    /// Name and API of the GPU, as far as the browser tells.
    pub fn gpu(&self) -> String {
        let info = self.context.adapter.get_info();
        format!("{} ({:?})", info.name, info.backend)
    }

    pub fn scenes() -> Vec<String> {
        scenes::ALL.iter().map(|scene| scene.name.into()).collect()
    }

    /// As large as fits into the canvas.
    pub fn draw_scene(&self, index: usize) -> Result<(), JsError> {
        let scene = scenes::ALL.get(index).ok_or_else(unknown)?;
        self.draw(|renderer, target, (width, height)| {
            let scale = (width / scenes::WIDTH as f32).min(height / scenes::HEIGHT as f32);
            let picture = scene.picture(Affine::scale(scale, scale));
            renderer.render(&picture, target, Some(scenes::BACKGROUND))
        })
    }

    /// `scroll` is in pixels of the canvas. Returns where the page really is, because it
    /// ends somewhere.
    pub fn draw_page(&self, scroll: f32) -> Result<f32, JsError> {
        let mut position = 0.0;
        self.draw(|renderer, target, (width, height)| {
            let state = &mut *self.page.borrow_mut();
            let scale = width / PAGE_WIDTH;
            if state.page.scale != scale {
                state.page.scale = scale;
                state.picture = state.page.picture();
            }
            position = scroll.min(state.page.height() * scale - height).max(0.0);
            let content = TiledPicture {
                picture: &state.picture,
                area: Rect::from_ltrb(0.0, 0.0, width, height),
                origin: Point::new(0.0, -position),
                background: Color::WHITE,
            };
            renderer.render_tiled(&mut state.cache, &content, target, Some(Color::WHITE))
        })?;
        Ok(position)
    }

    /// The largest difference to the CPU renderer in any channel, and the number of pixels
    /// that differ by more than they may.
    pub async fn compare_scene(&self, index: usize, scale: f32) -> Result<Vec<u32>, JsError> {
        let scene = scenes::ALL.get(index).ok_or_else(unknown)?;
        let picture = scene.picture(Affine::scale(scale, scale));
        let size = |v: u32| (v as f32 * scale) as u32;
        let (width, height) = (size(scenes::WIDTH), size(scenes::HEIGHT));
        let clear = Some(scenes::BACKGROUND);
        let backend = self.context.backend();
        let target = Offscreen::new(&backend, width, height).map_err(js)?;
        // Nothing may be borrowed while this waits, because the page can go on.
        self.offscreen
            .borrow_mut()
            .render(&picture, target.texture(), clear)
            .map_err(js)?;
        let data = backend
            .read_texture_async(target.texture())
            .await
            .map_err(js)?;
        let actual = Pixmap::from_premultiplied(width, height, data)
            .ok_or_else(|| JsError::new("the GPU returned the wrong number of pixels"))?;
        let expected = pwart::raster::render(&picture, width, height, clear);
        // The page runs on all kinds of GPUs, so it does not expect the best of them.
        let found = difference(&expected, &actual, scene.tolerance(true));
        Ok(vec![found.max_channel.into(), found.outliers as u32])
    }

    /// Scrolls through the page without showing it, and waits until the GPU is done with all
    /// frames. Works even if the browser slows down everything on screen.
    pub async fn scroll_offscreen(&self, frames: u32) -> Result<(), JsError> {
        let backend = self.context.backend();
        let (width, height) = (self.canvas.width().max(1), self.canvas.height().max(1));
        let target = Offscreen::new(&backend, width, height).map_err(js)?;
        let scale = width as f32 / PAGE_WIDTH;
        let page = Page {
            cards: 200,
            scale,
            cursor: false,
        };
        let picture = page.picture();
        let mut cache = TileCache::new();
        for frame in 0..frames {
            let content = TiledPicture {
                picture: &picture,
                area: Rect::from_ltrb(0.0, 0.0, width as f32, height as f32),
                origin: Point::new(0.0, -40.0 * frame as f32),
                background: Color::WHITE,
            };
            self.offscreen
                .borrow_mut()
                .render_tiled(&mut cache, &content, target.texture(), None)
                .map_err(js)?;
        }
        backend
            .read_texture_async(target.texture())
            .await
            .map_err(js)?;
        Ok(())
    }

    /// Browsers take the GPU away when it is busy for too long, or when the computer
    /// sleeps. The page then has to make a new `App`.
    pub fn is_lost(&self) -> bool {
        self.context.backend().is_lost()
    }

    /// Acts as if the browser had done that.
    pub fn lose_gpu(&self) {
        self.context.device.destroy();
    }

    /// Mistakes that WebGPU reported since the last call.
    pub fn take_complaints(&self) -> Vec<String> {
        let list = &self.complaints;
        std::mem::take(&mut *list.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl App {
    fn draw(
        &self,
        draw: impl FnOnce(
            &mut Renderer<WgpuBackend>,
            &WgpuTexture,
            (f32, f32),
        ) -> Result<(), pwart::gpu::Error>,
    ) -> Result<(), JsError> {
        let mut config = self.config.borrow_mut();
        let size = (self.canvas.width().max(1), self.canvas.height().max(1));
        if (config.width, config.height) != size {
            (config.width, config.height) = size;
            self.surface.configure(&self.context.device, &config);
        }
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            other => return Err(JsError::new(&format!("no image to draw into: {other:?}"))),
        };
        let target = WgpuTexture::from(frame.texture.clone());
        let size = (size.0 as f32, size.1 as f32);
        draw(&mut self.window.borrow_mut(), &target, size).map_err(js)?;
        self.context.queue.present(frame);
        Ok(())
    }
}

fn unknown() -> JsError {
    JsError::new("there is no such scene")
}

fn js(error: impl Display) -> JsError {
    JsError::new(&error.to_string())
}
