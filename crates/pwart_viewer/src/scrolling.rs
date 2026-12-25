//! A long page that can be scrolled, with a blinking cursor. Shows how a host uses a
//! `TileCache`, and measures whether scrolling keeps up with the display.

use std::time::{Duration, Instant};

use pwart::{
    Picture, Point, Rect,
    gpu::{Error, Renderer, TileCache, TiledPicture, wgpu},
};
use pwart_testing::{
    page::{PAGE_WIDTH, Page},
    scenes::BACKGROUND,
};

const CARDS: u32 = 1000;
const BLINK: Duration = Duration::from_millis(500);

/// Device pixels per frame when scrolling on its own.
const STEP: f32 = 40.0;

pub struct ScrollingPage {
    page: Page,
    picture: Picture,
    cache: TileCache,
    /// Pixels above the window.
    scroll: f32,
    next_blink: Instant,
    test: Option<ScrollTest>,
}

/// Scrolls on its own for a while and notes when each frame was drawn.
struct ScrollTest {
    length: Duration,
    frames: Vec<Instant>,
    /// Time spent in `render_tiled`.
    work: Vec<Duration>,
    /// Of the window, in pixels.
    size: (f32, f32),
}

impl ScrollingPage {
    /// With `test`, scrolls by itself for that long.
    pub fn new(test: Option<Duration>) -> Self {
        let page = Page {
            cards: CARDS,
            scale: 1.0,
            cursor: true,
        };
        Self {
            picture: page.picture(),
            page,
            cache: TileCache::new(),
            scroll: 0.0,
            next_blink: Instant::now() + BLINK,
            test: test.map(|length| ScrollTest {
                length,
                frames: Vec::new(),
                work: Vec::new(),
                size: (0.0, 0.0),
            }),
        }
    }

    pub fn scroll_by(&mut self, pixels: f32) {
        self.scroll += pixels;
    }

    pub fn is_testing(&self) -> bool {
        self.test.is_some()
    }

    /// When to draw again, even if nobody touches anything.
    pub fn next_blink(&self) -> Instant {
        self.next_blink
    }

    pub fn blink(&mut self) {
        self.page.cursor = !self.page.cursor;
        self.next_blink = Instant::now() + BLINK;
        // Everything is recorded again, and the cache finds out what is different.
        self.picture = self.page.picture();
    }

    pub fn draw(&mut self, renderer: &mut Renderer, view: &wgpu::TextureView) -> Result<(), Error> {
        let size = (
            view.texture().width() as f32,
            view.texture().height() as f32,
        );
        let scale = size.0 / PAGE_WIDTH;
        if self.page.scale != scale {
            self.scroll *= scale / self.page.scale;
            self.page.scale = scale;
            self.picture = self.page.picture();
        }
        if self.test.is_some() {
            self.scroll += STEP;
        }
        let last = (self.page.height() * scale - size.1).max(0.0);
        self.scroll = self.scroll.clamp(0.0, last);
        let content = TiledPicture {
            picture: &self.picture,
            area: Rect::from_ltrb(0.0, 0.0, size.0, size.1),
            origin: Point::new(0.0, -self.scroll),
            background: BACKGROUND,
        };
        let started = Instant::now();
        renderer.render_tiled(&mut self.cache, &content, view, Some(BACKGROUND))?;
        if let Some(test) = &mut self.test {
            test.work.push(started.elapsed());
            test.size = size;
        }
        Ok(())
    }

    /// Call when a frame is on its way to the display. Returns the result once the test
    /// is over.
    pub fn frame_done(&mut self) -> Option<String> {
        let test = self.test.as_mut()?;
        test.frames.push(Instant::now());
        let elapsed = test.frames[0].elapsed();
        (elapsed >= test.length).then(|| test.result())
    }
}

impl ScrollTest {
    fn result(&self) -> String {
        // The first frames draw the whole window and wait for it to appear.
        let skipped = 30.min(self.frames.len() / 2);
        let pairs = self.frames[skipped..].windows(2);
        let mut gaps: Vec<f64> = pairs.map(|p| (p[1] - p[0]).as_secs_f64() * 1e3).collect();
        let mut work: Vec<f64> = self.work[skipped..]
            .iter()
            .map(|t| t.as_secs_f64() * 1e3)
            .collect();
        gaps.sort_by(f64::total_cmp);
        work.sort_by(f64::total_cmp);
        let at = |sorted: &[f64], share: f64| {
            let index = (sorted.len() as f64 * share) as usize;
            sorted
                .get(index.min(sorted.len().saturating_sub(1)))
                .copied()
        };
        let row =
            |sorted: &[f64]| [0.5, 0.99, 1.0].map(|share| at(sorted, share).unwrap_or(f64::NAN));
        let ([a, b, c], [d, e, f]) = (row(&gaps), row(&work));
        let typical = a;
        let late = gaps.iter().filter(|gap| **gap > 1.5 * typical).count();
        format!(
            "{} x {} pixels, {} frames, {:.1} per second\n\
             between frames: median {a:.2} ms, 99% {b:.2} ms, worst {c:.2} ms, {late} late\n\
             CPU per frame:  median {d:.2} ms, 99% {e:.2} ms, worst {f:.2} ms",
            self.size.0,
            self.size.1,
            gaps.len(),
            1e3 * gaps.len() as f64 / gaps.iter().sum::<f64>(),
        )
    }
}
