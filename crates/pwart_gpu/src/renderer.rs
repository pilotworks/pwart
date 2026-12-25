use std::time::Duration;

use pwart_core::{Color, ColorRange, Picture, Point, Rect};
use pwart_hal::{Backend, Extent, Load, Place, Texture, TextureFormat};
use pwart_raster::PixelRect;

use crate::{
    Error, PathMethod, TileStats,
    filters::{device_rect, pixel_rect, trimmed},
    layers::{create_target, texture_size},
    masks::DEFAULT_WORK,
    plan::{Caches, DEFAULT_LAYER_BYTES, DEFAULT_PIXELS, Plan},
    recorder::Recorder,
    shape::{ShapePipeline, Target, stored},
    tile_pipeline::{Placement, TilePipeline, TileTexture},
    tiles::{TileGrid, VisibleTile},
};

#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct RendererOptions {
    /// `Rgba16Float` holds colors outside of `0..=1`, for wide color and HDR. The system has
    /// to be told that it is extended sRGB, encoded like usual and not linear.
    pub target_format: TextureFormat,
}

impl RendererOptions {
    /// `target_format` is that of every texture it will draw into.
    pub const fn new(target_format: TextureFormat) -> Self {
        Self { target_format }
    }
}

/// What the last frame cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrameStats {
    pub draw_calls: usize,
    /// Commands left after dropping the invisible ones.
    pub instances: usize,
    /// More than one if there are layers, filters, or blend modes that read the
    /// backdrop.
    pub passes: usize,
    /// Masks of paths and glyphs that were not in the cache.
    pub masks_rasterized: usize,
    /// Everything sent to the GPU: tables, masks and images.
    pub uploaded_bytes: u64,
    /// Paths and glyphs that are missing, because this frame already had enough to
    /// do. Draw another frame to see them.
    pub postponed: usize,
    /// Whatever is missing because it exceeds the [`RenderLimits`], and will not appear
    /// in the next frame either.
    pub refused: usize,
}

/// Protects against pictures that would take forever, or all of the memory. Anyone
/// can put such things on a web page.
///
/// The default leaves room for everything that is not absurd.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderLimits {
    /// Work for turning paths into masks in each frame, in steps of a few
    /// nanoseconds. Masks are kept, so a path only counts in its first frame.
    pub path_steps: u64,
    /// Memory for the textures of all layers and filters in a frame, in bytes. Frames
    /// with many layers get by with less, but take longer. Approximate.
    pub layer_bytes: u64,
    /// Pixels that the GPU draws in each picture, counted again for everything on top of
    /// each other. Clips, filters and special blend modes count several times. Systems
    /// reset a GPU that is busy for seconds, which affects other programs as well.
    pub pixels: u64,
}

impl Default for RenderLimits {
    fn default() -> Self {
        Self {
            path_steps: DEFAULT_WORK,
            layer_bytes: DEFAULT_LAYER_BYTES,
            pixels: DEFAULT_PIXELS,
        }
    }
}

/// How long the last frame took. See [`Renderer::start_profiling`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrameTimes {
    /// Turning the picture into batches, including the masks of new paths.
    pub plan: Duration,
    /// Handing buffers and textures to the driver.
    pub upload: Duration,
    /// Recording and submitting the passes.
    pub encode: Duration,
}

/// The time since any fixed moment. The library does not have a clock itself,
/// because there is none that works on every platform.
pub type Clock = fn() -> Duration;

/// A picture that is only partly visible. See [`Renderer::render_tiled`].
pub struct TiledPicture<'a> {
    pub picture: &'a Picture,
    /// Where it can be seen, in pixels of the target. Rounded out to whole pixels.
    pub area: Rect,
    /// Where on the target the origin of the picture is. Scrolling only changes this.
    /// Rounded to whole pixels.
    pub origin: Point,
    /// Below the picture. If it is translucent, the target shines through.
    pub background: Color,
}

/// Finished parts of a picture. See [`Renderer::render_tiled`].
pub struct TileCache<B: Backend> {
    grid: TileGrid,
    tiles: Option<TileTexture<B>>,
    /// What tiles are drawn into before they are copied, so that filters can see
    /// what is around them.
    scratch: Option<B::Texture>,
    /// Frames since the scratch texture was used.
    idle_frames: u32,
    /// What the textures belong to.
    owner: Option<(B, TextureFormat)>,
}

/// Frames that an unused scratch texture is kept for.
const MAX_IDLE_FRAMES: u32 = 30;

impl<B: Backend> Default for TileCache<B> {
    fn default() -> Self {
        Self::new()
    }
}

impl<B: Backend> TileCache<B> {
    /// Takes up no memory until it is used.
    pub fn new() -> Self {
        Self {
            grid: TileGrid::new(),
            tiles: None,
            scratch: None,
            idle_frames: 0,
            owner: None,
        }
    }

    /// What the last frame did.
    pub fn stats(&self) -> TileStats {
        self.grid.stats
    }

    /// A texture with at least the given size.
    fn scratch(&mut self, (width, height): (u32, u32)) -> Result<Option<&B::Texture>, Error> {
        let Some((gpu, format)) = &self.owner else {
            return Ok(None);
        };
        self.idle_frames = 0;
        let old = self
            .scratch
            .as_ref()
            .map_or((0, 0), |t| (t.width(), t.height()));
        if old.0 < width || old.1 < height {
            let (width, height) = (width.max(old.0), height.max(old.1));
            let texture = create_target(gpu, "tile scratch", *format, width, height)?;
            self.scratch = Some(texture);
        }
        Ok(self.scratch.as_ref())
    }
}

/// Owns every pipeline. All of them are created up front, never during a frame.
///
/// `B` is the graphics API it draws with.
pub struct Renderer<B: Backend> {
    gpu: B,
    format: TextureFormat,
    shape: ShapePipeline<B>,
    tiles: TilePipeline<B>,
    plan: Plan,
    caches: Caches,
    /// Off only in tests, to compare against drawing one command at a time.
    merge_batches: bool,
    /// Off only in tests, to act as if no target could be copied.
    allow_target_copies: bool,
    stats: FrameStats,
    /// In this frame.
    refused_layers: usize,
    times: FrameTimes,
    /// Set while frames are measured.
    clock: Option<Clock>,
}

impl<B: Backend> Renderer<B> {
    /// Creates every pipeline, which takes some milliseconds. Keep it for as long as
    /// anything is drawn.
    pub fn new(gpu: B, options: RendererOptions) -> Result<Self, Error> {
        let format = options.target_format;
        if format.is_srgb() {
            return Err(Error::SrgbTarget(format));
        }
        let limits = gpu.capabilities();
        let mut renderer = Self {
            format,
            shape: ShapePipeline::new(&gpu, format)?,
            tiles: TilePipeline::new(&gpu, format)?,
            gpu,
            plan: Plan::default(),
            caches: Caches::new(limits.max_texture_size, limits.max_texture_layers),
            merge_batches: true,
            allow_target_copies: true,
            stats: FrameStats::default(),
            refused_layers: 0,
            times: FrameTimes::default(),
            clock: None,
        };
        renderer.caches.masks.has_compute = limits.has_compute;
        if format == TextureFormat::Rgba16Float {
            renderer.plan.range = ColorRange::Wide;
        }
        Ok(renderer)
    }

    /// Paths look the same either way, except for rounding.
    pub fn set_path_method(&mut self, method: PathMethod) {
        self.caches.masks.method = method;
    }

    /// Applies from the next frame on.
    pub fn set_limits(&mut self, limits: RenderLimits) {
        self.caches.masks.work_per_frame = limits.path_steps;
        self.caches.max_layer_bytes = limits.layer_bytes;
        self.caches.max_pixels = limits.pixels;
        self.shape.set_max_layer_bytes(limits.layer_bytes);
    }

    /// Measures every frame from now on. Has a small cost of its own.
    pub fn start_profiling(&mut self, clock: Clock) {
        self.clock = Some(clock);
        self.gpu.start_timing();
    }

    /// What the last frame cost.
    pub fn stats(&self) -> FrameStats {
        self.stats
    }

    /// CPU times of the last frame. Zero if they are not being measured.
    pub fn times(&self) -> FrameTimes {
        self.times
    }

    /// How long the GPU worked on a recent frame. Each result is returned once, and
    /// some time after the frame. `None` as well if the device cannot do it, or if
    /// nothing is being measured.
    pub fn take_gpu_time(&mut self) -> Option<Duration> {
        self.gpu.take_gpu_time()
    }

    fn now(&self) -> Duration {
        self.clock.map_or(Duration::ZERO, |clock| clock())
    }

    /// Draws `picture` and submits the work. Does not wait for the GPU.
    ///
    /// `clear: None` keeps the previous content of the target. Nothing is drawn
    /// when an error is returned.
    ///
    /// Blend modes such as `Multiply` read what is already there. That is faster
    /// if the target can be copied, see [`Texture::is_copyable`]. Otherwise, and
    /// without a clear color, such pictures are an error.
    pub fn render(
        &mut self,
        picture: &Picture,
        target: &B::Texture,
        clear: Option<Color>,
    ) -> Result<(), Error> {
        let result = self.try_render(picture, target, clear);
        self.free_memory_after(&result);
        result
    }

    /// Gives back the memory of everything that can be made again: masks, images, layers.
    /// The next frame takes longer. For when the system asks for it, or when nothing will
    /// be drawn for a while. A [`TileCache`] is separate, and can just be dropped.
    pub fn free_memory(&mut self) {
        self.caches.masks.slots.reset();
        self.caches.small_images.reset();
        self.shape.free_memory(&self.gpu);
    }

    /// Without this, the next frame would fail as well.
    fn free_memory_after(&mut self, result: &Result<(), Error>) {
        if matches!(result, Err(Error::OutOfMemory)) {
            self.free_memory();
        }
    }

    fn try_render(
        &mut self,
        picture: &Picture,
        target: &B::Texture,
        clear: Option<Color>,
    ) -> Result<(), Error> {
        self.begin_frame();
        let bounds = Rect::from_ltrb(0.0, 0.0, target.width() as f32, target.height() as f32);
        let recorder = self.draw(picture, bounds, target, clear)?;
        self.submit(recorder, true);
        Ok(())
    }

    /// Draws a picture that is larger than the target or hardly changes, such as a
    /// page that can be scrolled. What was drawn before is kept in `cache` and only
    /// drawn again where the picture has changed.
    ///
    /// Use one cache for each such picture. A cache may see a new picture every
    /// time: the parts that are different are found automatically.
    ///
    /// The result is the same as from [`render`](Self::render), with these exceptions:
    /// blend modes and backdrop filters only see the picture and its background, not
    /// what is on the target, and backdrop filters also read what is out of view.
    pub fn render_tiled(
        &mut self,
        cache: &mut TileCache<B>,
        content: &TiledPicture<'_>,
        target: &B::Texture,
        clear: Option<Color>,
    ) -> Result<(), Error> {
        let result = self.try_render_tiled(cache, content, target, clear);
        if matches!(result, Err(Error::OutOfMemory)) {
            // Some of its tiles may never have been drawn.
            *cache = TileCache::new();
        }
        self.free_memory_after(&result);
        result
    }

    fn try_render_tiled(
        &mut self,
        cache: &mut TileCache<B>,
        content: &TiledPicture<'_>,
        target: &B::Texture,
        clear: Option<Color>,
    ) -> Result<(), Error> {
        self.begin_frame();
        let is_ours = cache
            .owner
            .as_ref()
            .is_some_and(|(gpu, format)| gpu.is_same_device(&self.gpu) && *format == self.format);
        if !is_ours {
            // A new cache, or one from before a device was lost.
            *cache = TileCache::new();
            cache.owner = Some((self.gpu.clone(), self.format));
        }
        let target_size = (target.width(), target.height());
        let whole = PixelRect::new(0, 0, target_size.0 as i32, target_size.1 as i32);
        let area = pixel_rect(content.area).intersection(whole);
        // Casts saturate, and NaN becomes 0.
        let origin = (
            content.origin.x.round() as i32,
            content.origin.y.round() as i32,
        );
        let shift = |v: i32, by: i32| v.saturating_sub(by);
        let view = PixelRect::new(
            shift(area.left, origin.0),
            shift(area.top, origin.1),
            shift(area.right, origin.0),
            shift(area.bottom, origin.1),
        );
        let mut visible = Vec::new();
        if !view.is_empty() {
            let max_tiles = self.gpu.capabilities().max_texture_layers as usize;
            let grid = &mut cache.grid;
            if grid.reserve(whole.right, whole.bottom, max_tiles) || cache.tiles.is_none() {
                let (size, count) = (grid.tile_size as u32, grid.capacity() as u32);
                cache.tiles = Some(self.tiles.create_texture(&self.gpu, size, count)?);
            }
            let started = self.now();
            grid.update(content.picture, content.background, &mut self.caches.runs);
            visible = grid.place(view);
            self.times.plan += self.now() - started;
            let areas = grid.outdated(&visible);
            let mut incomplete = Vec::new();
            for area in areas {
                let postponed = self.stats.postponed;
                self.draw_tiles(cache, content, area, &visible)?;
                if self.stats.postponed > postponed {
                    incomplete.push(area);
                }
            }
            cache.grid.finish(&visible, &incomplete);
        }

        let placement = Placement {
            target_size,
            area,
            origin,
        };
        self.stats.uploaded_bytes += self.tiles.upload(&self.gpu, &visible, &placement)?;
        let mut recorder = self.recorder();
        let load = clear.map_or(Load::Keep, |c| Load::Clear(stored(c, self.plan.range)));
        if let Some(tiles) = &cache.tiles {
            self.tiles
                .draw(&mut recorder, tiles, visible.len(), target, load);
        } else {
            recorder.begin_pass("clear", target, load);
        }
        self.stats.draw_calls += 1;
        self.submit(recorder, true);
        cache.idle_frames += 1;
        if cache.idle_frames > MAX_IDLE_FRAMES {
            cache.scratch = None;
        }
        Ok(())
    }

    /// Draws part of a picture and copies it to where it is visible.
    fn draw_tiles(
        &mut self,
        cache: &mut TileCache<B>,
        content: &TiledPicture<'_>,
        area: PixelRect,
        visible: &[VisibleTile],
    ) -> Result<(), Error> {
        let max = self.gpu.capabilities().max_texture_size;
        let needed = trimmed(pixel_rect(cache.grid.needed_for(area)), area, max as i32);
        let size = texture_size(needed.width(), needed.height(), max);
        let (Some(scratch), background) = (cache.scratch(size)?.cloned(), content.background)
        else {
            return Ok(());
        };
        let needed_device = device_rect(needed);
        let mut recorder = self.draw(content.picture, needed_device, &scratch, Some(background))?;
        let Some(tiles) = &cache.tiles else {
            return Ok(());
        };
        for tile in visible {
            let part = tile.area.intersection(area);
            if part.is_empty() {
                continue;
            }
            let place = |corner: PixelRect, layer| Place {
                x: (part.left - corner.left) as u32,
                y: (part.top - corner.top) as u32,
                layer,
            };
            recorder.copy_texture(
                (&scratch, place(needed, 0)),
                (&tiles.texture, place(tile.area, tile.layer)),
                Extent {
                    width: part.width(),
                    height: part.height(),
                    layers: 1,
                },
            );
        }
        self.submit(recorder, false);
        Ok(())
    }

    /// Records the drawing of everything in `region`, which is in pixels of the
    /// picture. Its corner ends up in the corner of the target.
    fn draw(
        &mut self,
        picture: &Picture,
        region: Rect,
        target: &B::Texture,
        clear: Option<Color>,
    ) -> Result<Recorder<B>, Error> {
        let size = (target.width(), target.height());
        let is_readable = self.allow_target_copies && target.is_copyable();
        let started = self.now();
        self.caches.begin_frame();
        self.plan.build(
            picture,
            region,
            &mut self.caches,
            self.merge_batches,
            is_readable,
        )?;
        if self.plan.avoids_reading_target() && clear.is_none() {
            return Err(Error::TargetNotReadable);
        }
        let planned = self.now();
        self.stats.draw_calls += self.plan.batches.len();
        self.stats.instances += self.plan.instances.len();
        self.stats.masks_rasterized += self.caches.masks.slots.misses;
        self.stats.postponed = self.caches.masks.postponed;
        self.refused_layers += self.plan.refused;
        self.stats.refused = self.caches.masks.refused + self.refused_layers;
        self.stats.uploaded_bytes +=
            self.shape
                .upload(&self.gpu, &self.plan, &mut self.caches, size)?;
        let uploaded = self.now();

        let mut recorder = self.recorder();
        let target = Target {
            texture: target,
            clear,
        };
        self.shape
            .encode(&self.gpu, &mut recorder, &self.plan, &target)?;
        // Do not keep images alive until the next frame.
        self.plan.images.clear();
        self.stats.passes = recorder.passes;
        self.times.plan += planned - started;
        self.times.upload += uploaded - planned;
        self.times.encode += self.now() - uploaded;
        Ok(recorder)
    }

    fn recorder(&self) -> Recorder<B> {
        Recorder::new(&self.gpu, self.stats.passes)
    }

    fn submit(&mut self, recorder: Recorder<B>, is_last: bool) {
        let started = self.now();
        self.stats.passes = recorder.passes;
        recorder.submit(is_last);
        self.times.encode += self.now() - started;
    }

    fn begin_frame(&mut self) {
        self.stats = FrameStats::default();
        self.refused_layers = 0;
        self.caches.masks.begin_frame();
        self.times = FrameTimes::default();
    }
}

#[cfg(test)]
mod memory_tests {
    use pwart_core::Affine;
    use pwart_testing::{CheckingBackend, scenes};

    use super::*;

    #[test]
    fn a_failed_frame_gives_back_everything() {
        let gpu = CheckingBackend::default();
        let options = RendererOptions {
            target_format: TextureFormat::Rgba8Unorm,
        };
        let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
        let target = gpu.target(scenes::WIDTH, scenes::HEIGHT);
        let draw = |renderer: &mut Renderer<_>, name: &str| {
            let picture = scenes::find(name).unwrap().picture(Affine::IDENTITY);
            renderer.render(&picture, &target, Some(Color::WHITE))
        };
        draw(&mut renderer, "layer_nested").unwrap();
        draw(&mut renderer, "text_sizes").unwrap();
        assert!(renderer.shape.layer_bytes() > 0);
        assert!(renderer.caches.masks.slots.page_count() > 0);
        gpu.set_room(Some(0));
        let result = draw(&mut renderer, "filter_blur");
        assert!(matches!(result, Err(Error::OutOfMemory)));
        assert_eq!(renderer.shape.layer_bytes(), 0);
        assert_eq!(renderer.caches.masks.slots.page_count(), 0);
    }
}

#[cfg(test)]
mod wgpu_tests {
    fn backend() -> pwart_wgpu::WgpuBackend {
        pwart_wgpu::WgpuContext::headless().unwrap().backend()
    }

    include!("renderer_tests.rs");
}

#[cfg(all(test, target_vendor = "apple"))]
mod metal_tests {
    fn backend() -> pwart_metal::MetalBackend {
        pwart_metal::MetalBackend::system_default().expect("no GPU with Metal")
    }

    include!("renderer_tests.rs");
}
