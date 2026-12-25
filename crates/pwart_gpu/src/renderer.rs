use std::time::Duration;

use pwart_core::{Color, Picture, Point, Rect};
use pwart_raster::PixelRect;

use crate::{
    Error, TileStats,
    filters::{device_rect, pixel_rect, trimmed},
    layers::{create_target, texture_size},
    masks::DEFAULT_WORK,
    plan::{Caches, DEFAULT_LAYER_BYTES, Plan},
    recorder::{GpuTimer, Recorder},
    shape::{ShapePipeline, Target, to_wgpu},
    tile_pipeline::{Placement, TilePipeline, TileTexture},
    tiles::{TileGrid, VisibleTile},
};

pub struct RendererOptions {
    pub target_format: wgpu::TextureFormat,
}

/// What the last frame cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
    /// Paths, glyphs and layers that are missing because they exceed the
    /// [`RenderLimits`] on their own.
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
}

impl Default for RenderLimits {
    fn default() -> Self {
        Self {
            path_steps: DEFAULT_WORK,
            layer_bytes: DEFAULT_LAYER_BYTES,
        }
    }
}

/// How long the last frame took. See [`Renderer::start_profiling`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

struct Profiler {
    clock: Clock,
    gpu: Option<GpuTimer>,
}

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
pub struct TileCache {
    grid: TileGrid,
    tiles: Option<TileTexture>,
    /// What tiles are drawn into before they are copied, so that filters can see
    /// what is around them.
    scratch: Option<wgpu::Texture>,
    /// Frames since the scratch texture was used.
    idle_frames: u32,
    /// What the textures belong to.
    owner: Option<(wgpu::Device, wgpu::TextureFormat)>,
}

/// Frames that an unused scratch texture is kept for.
const MAX_IDLE_FRAMES: u32 = 30;

impl Default for TileCache {
    fn default() -> Self {
        Self::new()
    }
}

impl TileCache {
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
    fn scratch(&mut self, (width, height): (u32, u32)) -> Option<&wgpu::Texture> {
        let (device, format) = self.owner.as_ref()?;
        self.idle_frames = 0;
        let old = self
            .scratch
            .as_ref()
            .map_or((0, 0), |t| (t.width(), t.height()));
        if old.0 < width || old.1 < height {
            let (width, height) = (width.max(old.0), height.max(old.1));
            let texture = create_target(device, "tile scratch", *format, width, height);
            self.scratch = Some(texture);
        }
        self.scratch.as_ref()
    }
}

/// Owns every pipeline. All of them are created up front, never during a frame.
pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
    shape: ShapePipeline,
    tiles: TilePipeline,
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
    profiler: Option<Profiler>,
}

impl Renderer {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        options: RendererOptions,
    ) -> Result<Self, Error> {
        let format = options.target_format;
        if format != format.remove_srgb_suffix() {
            return Err(Error::SrgbTarget(format));
        }
        let limits = device.limits();
        Ok(Self {
            device: device.clone(),
            queue: queue.clone(),
            format,
            shape: ShapePipeline::new(device, format),
            tiles: TilePipeline::new(device, format),
            plan: Plan::default(),
            caches: Caches::new(
                limits.max_texture_dimension_2d,
                limits.max_texture_array_layers,
            ),
            merge_batches: true,
            allow_target_copies: true,
            stats: FrameStats::default(),
            refused_layers: 0,
            times: FrameTimes::default(),
            profiler: None,
        })
    }

    pub fn set_limits(&mut self, limits: RenderLimits) {
        self.caches.masks.work_per_frame = limits.path_steps;
        self.caches.max_layer_bytes = limits.layer_bytes;
        self.shape.set_max_layer_bytes(limits.layer_bytes);
    }

    /// Measures every frame from now on. Has a small cost of its own.
    pub fn start_profiling(&mut self, clock: Clock) {
        self.profiler = Some(Profiler {
            clock,
            gpu: GpuTimer::new(&self.device, &self.queue),
        });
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
    /// only after the device was polled. `None` as well if the device lacks
    /// `TIMESTAMP_QUERY`, or if nothing is being measured.
    pub fn take_gpu_time(&mut self) -> Option<Duration> {
        self.profiler.as_mut()?.gpu.as_mut()?.take_result()
    }

    fn now(&self) -> Duration {
        self.profiler
            .as_ref()
            .map_or(Duration::ZERO, |p| (p.clock)())
    }

    /// Draws `picture` and submits the work. Does not wait for the GPU.
    ///
    /// `clear: None` keeps the previous content of the target. Nothing is drawn
    /// when an error is returned.
    ///
    /// Blend modes such as `Multiply` read what is already there. That is faster
    /// if the texture of the target has the usage `COPY_SRC`. Without it, and
    /// without a clear color, such pictures are an error.
    pub fn render(
        &mut self,
        picture: &Picture,
        target: &wgpu::TextureView,
        clear: Option<Color>,
    ) -> Result<(), Error> {
        self.begin_frame();
        let texture = target.texture();
        let bounds = Rect::from_ltrb(0.0, 0.0, texture.width() as f32, texture.height() as f32);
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
        cache: &mut TileCache,
        content: &TiledPicture<'_>,
        target: &wgpu::TextureView,
        clear: Option<Color>,
    ) -> Result<(), Error> {
        self.begin_frame();
        let owner = Some((self.device.clone(), self.format));
        if cache.owner != owner {
            // A new cache, or one from before a device was lost.
            *cache = TileCache::new();
            cache.owner = owner;
        }
        let texture = target.texture();
        let target_size = (texture.width(), texture.height());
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
            let max_tiles = self.device.limits().max_texture_array_layers as usize;
            let grid = &mut cache.grid;
            if grid.reserve(whole.right, whole.bottom, max_tiles) || cache.tiles.is_none() {
                let (size, count) = (grid.tile_size as u32, grid.capacity() as u32);
                cache.tiles = Some(self.tiles.create_texture(&self.device, size, count));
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
        let (device, queue) = (&self.device, &self.queue);
        self.stats.uploaded_bytes += self.tiles.upload(device, queue, &visible, &placement)?;
        let mut recorder = self.recorder();
        let load = clear.map_or(wgpu::LoadOp::Load, |c| wgpu::LoadOp::Clear(to_wgpu(c)));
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
        cache: &mut TileCache,
        content: &TiledPicture<'_>,
        area: PixelRect,
        visible: &[VisibleTile],
    ) -> Result<(), Error> {
        let max = self.device.limits().max_texture_dimension_2d;
        let needed = trimmed(pixel_rect(cache.grid.needed_for(area)), area, max as i32);
        let size = texture_size(needed.width(), needed.height(), max);
        let (Some(scratch), background) = (cache.scratch(size).cloned(), content.background) else {
            return Ok(());
        };
        let view = scratch.create_view(&Default::default());
        let needed_device = device_rect(needed);
        let mut recorder = self.draw(content.picture, needed_device, &view, Some(background))?;
        let Some(tiles) = &cache.tiles else {
            return Ok(());
        };
        for tile in visible {
            let part = tile.area.intersection(area);
            if part.is_empty() {
                continue;
            }
            let place = |corner: PixelRect, z| wgpu::Origin3d {
                x: (part.left - corner.left) as u32,
                y: (part.top - corner.top) as u32,
                z,
            };
            recorder.encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    origin: place(needed, 0),
                    ..scratch.as_image_copy()
                },
                wgpu::TexelCopyTextureInfo {
                    origin: place(tile.area, tile.layer),
                    ..tiles.texture.as_image_copy()
                },
                wgpu::Extent3d {
                    width: part.width(),
                    height: part.height(),
                    depth_or_array_layers: 1,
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
        target: &wgpu::TextureView,
        clear: Option<Color>,
    ) -> Result<Recorder, Error> {
        let texture = target.texture();
        let size = (texture.width(), texture.height());
        let is_readable =
            self.allow_target_copies && texture.usage().contains(wgpu::TextureUsages::COPY_SRC);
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
        self.stats.uploaded_bytes += self.shape.upload(
            &self.device,
            &self.queue,
            &self.plan,
            &mut self.caches,
            size,
        )?;
        let uploaded = self.now();

        let mut recorder = self.recorder();
        let target = Target {
            view: target,
            clear,
        };
        self.shape
            .encode(&self.device, &mut recorder, &self.plan, &target);
        // Do not keep images alive until the next frame.
        self.plan.images.clear();
        self.stats.passes = recorder.passes;
        self.times.plan += planned - started;
        self.times.upload += uploaded - planned;
        self.times.encode += self.now() - uploaded;
        Ok(recorder)
    }

    fn recorder(&self) -> Recorder {
        let timer = self.profiler.as_ref().and_then(|p| p.gpu.as_ref());
        Recorder::new(&self.device, timer, self.stats.passes)
    }

    fn submit(&mut self, mut recorder: Recorder, is_last: bool) {
        let started = self.now();
        self.stats.passes = recorder.passes;
        let gpu = self.profiler.as_mut().and_then(|p| p.gpu.as_mut());
        let gpu = gpu.filter(|_| is_last);
        let queries = gpu.as_ref().map_or(0, |gpu| gpu.resolve(&mut recorder));
        self.queue.submit([recorder.encoder.finish()]);
        if let Some(gpu) = gpu {
            gpu.read_later(queries);
        }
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
mod tests {
    use pwart_core::{Affine, AlphaType, BlendMode, Canvas, Image, LayerPaint, Paint, Shader};
    use pwart_testing::{Tolerance, assert_images_match, random_picture, scenes};

    use super::*;
    use crate::{GpuContext, Offscreen};

    #[test]
    fn batching_does_not_change_a_single_pixel() {
        let gpu = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
        let target = Offscreen::new(&gpu.device, 200, 150).unwrap();
        let mut saved_draw_calls = 0;
        for seed in 0..100 {
            let picture = random_picture(seed, 200.0, 150.0, 80);
            let mut draw = |merge| {
                renderer.merge_batches = merge;
                renderer
                    .render(&picture, target.view(), Some(Color::WHITE))
                    .unwrap();
                let image = target.read(&gpu.device, &gpu.queue).unwrap();
                (image, renderer.stats())
            };
            let (separate, separate_stats) = draw(false);
            let (merged, merged_stats) = draw(true);
            assert_eq!(separate_stats.draw_calls, separate_stats.instances);
            assert_eq!(separate_stats.instances, merged_stats.instances);
            saved_draw_calls += separate_stats.draw_calls - merged_stats.draw_calls;
            let name = format!("batching-seed-{seed}");
            assert_images_match(&name, &separate, &merged, Tolerance::EXACT);
        }
        assert!(saved_draw_calls > 0, "nothing was ever merged");
    }

    #[test]
    fn textures_live_as_long_as_their_image() {
        let gpu = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
        let target = Offscreen::new(&gpu.device, 8, 8).unwrap();
        let area = Rect::from_ltrb(0.0, 0.0, 8.0, 8.0);

        let image = Image::from_rgba8(300, 1, vec![255; 1200], AlphaType::Premultiplied).unwrap();
        let mut canvas = Canvas::new(area);
        canvas.draw_rect(area, &Paint::new(Shader::image(image)));
        let picture = canvas.finish();
        for _ in 0..2 {
            renderer.render(&picture, target.view(), None).unwrap();
            assert_eq!(renderer.shape.cached_images(), 1);
        }
        drop(picture);
        let empty = Canvas::new(area).finish();
        renderer.render(&empty, target.view(), None).unwrap();
        assert_eq!(renderer.shape.cached_images(), 0);
    }

    /// Going through a layer must give the same pixels as reading the target.
    #[test]
    fn unreadable_targets_look_the_same() {
        let gpu = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
        let target = Offscreen::new(&gpu.device, scenes::WIDTH, scenes::HEIGHT).unwrap();
        let picture = scenes::find("blend_groups")
            .unwrap()
            .picture(Affine::IDENTITY);
        // Translucent, so the color of the target matters, too.
        let clear = Some(Color::new(0.2, 0.5, 0.9, 0.5));
        let mut draw = |allow| {
            renderer.allow_target_copies = allow;
            renderer.render(&picture, target.view(), clear).unwrap();
            assert_eq!(renderer.plan.avoids_reading_target(), !allow);
            target.read(&gpu.device, &gpu.queue).unwrap()
        };
        let (direct, indirect) = (draw(true), draw(false));
        assert_images_match("unreadable", &direct, &indirect, Tolerance::EXACT);

        let error = renderer.render(&picture, target.view(), None);
        assert!(matches!(error, Err(Error::TargetNotReadable)));
    }

    #[test]
    fn layers_share_textures_and_give_them_back() {
        let gpu = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
        let target = Offscreen::new(&gpu.device, 200, 200).unwrap();
        let area = Rect::from_ltrb(0.0, 0.0, 200.0, 200.0);
        let half = LayerPaint::new().with_alpha(0.5);
        // Ten groups in a row. Each one has a group inside, which is finished
        // before the next one begins.
        let mut canvas = Canvas::new(area);
        for i in 0..10 {
            let rect = Rect::from_xywh(5.0 * i as f32, 10.0, 30.0, 30.0);
            let paint = Paint::fill(Color::BLACK);
            canvas.with_layer(None, &half, |c| {
                c.draw_rect(rect, &paint);
                c.with_layer(None, &half, |c| {
                    c.draw_rect(rect, &paint);
                    c.draw_rect(rect, &paint);
                });
            });
        }
        let picture = canvas.finish();
        for _ in 0..3 {
            renderer.render(&picture, target.view(), None).unwrap();
            // The outer ones are all read by the target. One more for the insides.
            assert_eq!(renderer.shape.layer_textures(), 11);
            assert_eq!(renderer.stats().passes, 21);
        }
        let empty = Canvas::new(area).finish();
        for _ in 0..40 {
            renderer.render(&empty, target.view(), None).unwrap();
        }
        assert_eq!(renderer.shape.layer_textures(), 0);
    }

    /// Drawing layers in parts saves memory and changes no pixel.
    #[test]
    fn little_memory_is_enough_for_many_layers() {
        let gpu = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
        let target = Offscreen::new(&gpu.device, 256, 256).unwrap();
        let limited = RenderLimits {
            // Five textures of the size of the target.
            layer_bytes: 5 * 256 * 256 * 4,
            ..Default::default()
        };
        // A row of groups, some of them inside of others, that all cover everything.
        let mut canvas = Canvas::new(Rect::default());
        let half = LayerPaint::new().with_alpha(0.3);
        let multiply = half.clone().with_blend(BlendMode::Multiply);
        let draw = |c: &mut Canvas, i: usize| {
            let color = [Color::BLACK, Color::WHITE, Color::new(1.0, 0.3, 0.1, 1.0)][i % 3];
            for x in [0.0, 100.0] {
                let rect = Rect::from_xywh(x, 5.0 * i as f32, 156.0, 200.0);
                c.draw_rect(rect, &Paint::fill(color));
            }
        };
        for i in 0..50 {
            let paint = if i % 7 == 0 { &multiply } else { &half };
            canvas.with_layer(None, paint, |c| {
                draw(c, i);
                for j in 0..i % 4 {
                    c.with_layer(None, &half, |c| draw(c, i + j));
                }
            });
        }
        let picture = canvas.finish();
        for allow_target_copies in [true, false] {
            renderer.allow_target_copies = allow_target_copies;
            let mut draw = |limits| {
                renderer.set_limits(limits);
                let clear = Some(Color::new(0.2, 0.5, 0.9, 0.5));
                renderer.render(&picture, target.view(), clear).unwrap();
                let image = target.read(&gpu.device, &gpu.queue).unwrap();
                (image, renderer.stats())
            };
            // Before the pool gets to know large textures.
            let (little, little_stats) = draw(limited);
            let (all, all_stats) = draw(RenderLimits::default());
            assert_images_match("parts", &all, &little, Tolerance::EXACT);
            assert_eq!(little_stats.refused, 0);
            assert!(little_stats.passes > all_stats.passes);
        }
        let mut renderer = Renderer::new(
            &gpu.device,
            &gpu.queue,
            RendererOptions {
                target_format: Offscreen::FORMAT,
            },
        )
        .unwrap();
        renderer.set_limits(limited);
        renderer.render(&picture, target.view(), None).unwrap();
        // The pool may need a little more, because not every texture fits every layer.
        let bytes = renderer.shape.layer_bytes();
        assert!(bytes <= 2 * limited.layer_bytes, "{bytes} bytes");
        renderer.set_limits(RenderLimits::default());
        renderer.render(&picture, target.view(), None).unwrap();
        assert!(renderer.shape.layer_bytes() > 4 * limited.layer_bytes);
    }

    #[test]
    fn random_pictures_look_the_same_with_little_memory() {
        let gpu = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
        let target = Offscreen::new(&gpu.device, 200, 150).unwrap();
        let (mut complete, mut split) = (0, 0);
        for seed in 0..80 {
            let picture = random_picture(seed, 200.0, 150.0, 100);
            let mut draw = |layer_bytes| {
                renderer.set_limits(RenderLimits {
                    layer_bytes,
                    ..Default::default()
                });
                let clear = Some(Color::WHITE);
                renderer.render(&picture, target.view(), clear).unwrap();
                let image = target.read(&gpu.device, &gpu.queue).unwrap();
                (image, renderer.stats())
            };
            let (all, all_stats) = draw(1 << 30);
            for layer_bytes in [300_000, 600_000, 1 << 20] {
                let (little, stats) = draw(layer_bytes);
                split += usize::from(stats.passes > all_stats.passes);
                if stats.refused == 0 {
                    complete += 1;
                    let name = format!("memory-{seed}");
                    assert_images_match(&name, &all, &little, Tolerance::EXACT);
                }
            }
        }
        assert!(
            complete > 80 && split > 10,
            "{complete} complete, {split} split"
        );
    }

    #[test]
    fn copies_of_the_target_split_passes() {
        let gpu = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
        let target = Offscreen::new(&gpu.device, 200, 200).unwrap();
        let mut passes = |step: f32, blend| {
            let mut canvas = Canvas::new(Rect::from_ltrb(0.0, 0.0, 200.0, 200.0));
            for i in 0..5 {
                let rect = Rect::from_xywh(step * i as f32, 10.0, 20.0, 20.0);
                canvas.draw_rect(rect, &Paint::fill(Color::BLACK).with_blend(blend));
            }
            renderer
                .render(&canvas.finish(), target.view(), None)
                .unwrap();
            renderer.stats().passes
        };
        assert_eq!(passes(10.0, BlendMode::Plus), 1);
        // Apart from each other, one copy is enough.
        assert_eq!(passes(30.0, BlendMode::Multiply), 2);
        assert_eq!(passes(10.0, BlendMode::Multiply), 6);
    }
}
