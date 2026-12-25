//! Measures how long frames take, on the CPU and on the GPU.
//!
//! `cargo run --release -p pwart_bench [-- <part of a name>]`

mod pictures;
mod report;

use std::{
    error::Error,
    sync::OnceLock,
    time::{Duration, Instant},
};

use pwart::{
    Color, Picture, Point, Rect,
    gpu::{GpuContext, Offscreen, Renderer, RendererOptions, TileCache, TiledPicture, wgpu},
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

struct Bench {
    gpu: GpuContext,
    target: Offscreen,
    renderer: Renderer,
}

impl Bench {
    fn new() -> Result<Self, Box<dyn Error>> {
        let gpu = GpuContext::headless()?;
        let target = Offscreen::new(&gpu.device, WIDTH, HEIGHT)?;
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options)?;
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
        mut cache: Option<TileCache>,
    ) -> Result<Report, Box<dyn Error>> {
        let mut report = Report::default();
        for index in 0..WARM_UP + FRAMES {
            let Frame { picture, scroll } = next(index);
            let clear = Some(Color::WHITE);
            let target = self.target.view();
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
            self.gpu.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })?;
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
    let filter = std::env::args().nth(1).unwrap_or_default();
    let info = GpuContext::headless()?.adapter.get_info();
    println!("{} ({:?}), {WIDTH} x {HEIGHT}", info.name, info.backend);
    println!("median of {FRAMES} frames in ms, and the worst one\n");
    println!("{}", Report::HEADER);
    let direct = pictures::ALL.iter().map(|entry| (entry, false));
    let tiled = pictures::TILED.iter().map(|entry| (entry, true));
    for ((name, make), is_tiled) in direct.chain(tiled) {
        if name.contains(&filter) {
            // A new renderer each time, so that nothing is cached already.
            let report = Bench::new()?.run(make(), is_tiled.then(TileCache::new))?;
            println!("{}", report.row(name));
        }
    }
    Ok(())
}
