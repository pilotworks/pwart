//! Measures how long frames take, on the CPU and on the GPU.
//!
//! `cargo run --release -p pwart_bench [-- <backend> [<part of a name> [cpu | gpu]]]`
//!
//! The last argument says who turns paths into masks.

mod pictures;
mod report;

use std::{
    error::Error,
    sync::OnceLock,
    time::{Duration, Instant},
};

use pwart::{
    Color, Picture, Point, Rect,
    backend::wgpu::WgpuContext,
    gpu::{
        OFFSCREEN_FORMAT, Offscreen, PathMethod, Renderer, RendererOptions, TileCache,
        TiledPicture, hal::Backend,
    },
};
use report::{Measured, Report};

/// The screen of the development machine, a 14-inch MacBook Pro.
pub const WIDTH: u32 = 3024;
pub const HEIGHT: u32 = 1964;
pub const SCALE: f32 = 2.0;

/// Frames before measuring begins. They fill caches and wake up the GPU.
const WARM_UP: usize = 10;
const FRAMES: usize = 60;

fn clock() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

/// What to draw in one frame.
pub struct Frame {
    pub picture: Picture,
    /// How many pixels are above the window. Only for pictures on tiles.
    pub scroll: f32,
}

struct Bench<B: Backend> {
    gpu: B,
    target: Offscreen<B>,
    renderer: Renderer<B>,
}

impl<B: Backend> Bench<B> {
    fn new(gpu: B) -> Result<Self, Box<dyn Error>> {
        let target = Offscreen::new(&gpu, WIDTH, HEIGHT)?;
        let options = RendererOptions {
            target_format: OFFSCREEN_FORMAT,
        };
        let mut renderer = Renderer::new(gpu.clone(), options)?;
        renderer.start_profiling(clock);
        Ok(Self {
            gpu,
            target,
            renderer,
        })
    }

    /// Draws one frame after the other, waiting for each one. With a cache, frames
    /// are drawn by means of tiles.
    fn run(
        &mut self,
        mut next: impl FnMut(usize) -> Frame,
        mut cache: Option<TileCache<B>>,
    ) -> Result<Report, Box<dyn Error>> {
        let mut report = Report::default();
        for index in 0..WARM_UP + FRAMES {
            let Frame { picture, scroll } = next(index);
            let clear = Some(Color::WHITE);
            let target = self.target.texture();
            match &mut cache {
                None => self.renderer.render(&picture, target, clear)?,
                Some(cache) => {
                    let content = TiledPicture {
                        picture: &picture,
                        area: Rect::from_ltrb(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
                        origin: Point::new(0.0, -scroll),
                        background: Color::WHITE,
                    };
                    self.renderer.render_tiled(cache, &content, target, clear)?;
                }
            }
            self.gpu.wait();
            let measured = Measured {
                times: self.renderer.times(),
                gpu: self.renderer.take_gpu_time(),
                stats: self.renderer.stats(),
            };
            if index >= WARM_UP {
                report.add(measured);
            }
        }
        Ok(report)
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let backend = args.next().unwrap_or_else(|| "wgpu".into());
    let filter = args.next().unwrap_or_default();
    let method = match args.next().as_deref() {
        Some("cpu") => PathMethod::Cpu,
        Some("gpu") => PathMethod::Gpu,
        _ => PathMethod::Auto,
    };
    println!("{backend}, {WIDTH} x {HEIGHT}");
    match backend.as_str() {
        "wgpu" => run_all(&filter, method, || Ok(WgpuContext::headless()?.backend())),
        #[cfg(target_vendor = "apple")]
        "metal" => run_all(&filter, method, || {
            let backend = pwart::backend::metal::MetalBackend::system_default();
            Ok(backend.ok_or("there is no GPU with Metal")?)
        }),
        _ => Err("unknown backend, expected metal or wgpu".into()),
    }
}

fn run_all<B: Backend>(
    filter: &str,
    method: PathMethod,
    backend: impl Fn() -> Result<B, Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    println!("median of {FRAMES} frames in ms, and the worst one\n");
    println!("{}", Report::HEADER);
    let direct = pictures::ALL.iter().map(|entry| (entry, false));
    let tiled = pictures::TILED.iter().map(|entry| (entry, true));
    for ((name, make), is_tiled) in direct.chain(tiled) {
        if name.contains(filter) {
            // A new device each time, so that nothing is cached already.
            let bench = Bench::new(backend()?);
            let mut bench = bench?;
            bench.renderer.set_path_method(method);
            let report = bench.run(make(), is_tiled.then(TileCache::new))?;
            println!("{}", report.row(name));
        }
    }
    Ok(())
}
