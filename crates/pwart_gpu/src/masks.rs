//! Finds or makes the coverage masks of paths. Glyphs are paths, too.

use std::collections::HashSet;

use pwart_core::{Affine, Cap, Join, Path, Rect, Stroke};
use pwart_raster::{PixelRect, WorkLimit, path_bounds, path_mask_within, snap_position, tile_path};

use crate::{
    Error,
    compute::{MAX_WIDTH, output_rows},
    slots::{Content, Slot, SlotCache, SlotCacheOptions},
};

/// Masks up to this size are rasterized as a whole, even if partly hidden, so
/// they can be reused after scrolling. Larger ones are made in cells of this size.
const MAX_FULL_SIZE: u32 = 1024;

/// Where a mask is, in the atlas and on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlacedMask {
    /// Device pixels it covers. Has the size of the mask.
    pub device: PixelRect,
    pub slot: Slot,
}

/// Everything the pixels of a mask depend on. Moving by whole pixels keeps all
/// of it the same.
#[derive(PartialEq, Eq, Hash)]
pub(crate) struct MaskKey {
    path_id: u64,
    stroke: Option<StrokeKey>,
    /// Bits of the matrix and of the fractional part of the translation.
    transform: [u32; 6],
    /// Relative to the whole part of the translation.
    region: PixelRect,
}

#[derive(PartialEq, Eq, Hash)]
struct StrokeKey {
    join: Join,
    cap: Cap,
    fills: bool,
    /// Bits of the width, the miter limit, and the offset and lengths of dashes.
    numbers: Vec<u32>,
}

impl StrokeKey {
    fn new(stroke: &Stroke) -> Self {
        let mut numbers = vec![stroke.width, stroke.miter_limit];
        if let Some(dash) = &stroke.dash {
            numbers.push(dash.offset);
            numbers.extend(dash.lengths.iter());
        }
        Self {
            join: stroke.join,
            cap: stroke.cap,
            fills: stroke.fills,
            numbers: numbers.into_iter().map(f32::to_bits).collect(),
        }
    }
}

pub(crate) struct MaskCache {
    pub slots: SlotCache<MaskKey>,
    /// Steps that new masks may take in each frame.
    pub work_per_frame: u64,
    limit: WorkLimit,
    /// Masks that take more than a whole frame may.
    too_expensive: HashSet<MaskKey>,
    /// Masks that were left out in this frame, but can be made in a later one.
    pub postponed: usize,
    /// Masks that were left out because they are too expensive.
    pub refused: usize,
    pub method: PathMethod,
    /// The GPU can compute masks.
    pub has_compute: bool,
    /// Rows of the output that the masks of this frame already need.
    computed_rows: u32,
}

/// Who turns paths into masks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PathMethod {
    /// The GPU for large ones, and the CPU for all others.
    #[default]
    Auto,
    /// The CPU always. The same on every GPU.
    Cpu,
    /// The GPU whenever it can. For measurements and tests.
    Gpu,
}

/// Smaller masks take the CPU less time than it would take to prepare the work for the
/// GPU. In pixels.
const MIN_COMPUTED_AREA: u64 = 128 * 128;

/// 64 MiB of output per frame.
const MAX_COMPUTED_ROWS: u32 = (64 << 20) / MAX_WIDTH;

/// Costs about 0.2 seconds on the development machine.
pub(crate) const DEFAULT_WORK: u64 = 32_000_000;

/// Forgetting them only costs time.
const MAX_REMEMBERED: usize = 10_000;

impl MaskCache {
    pub fn new(max_page_size: u32, max_pages: u32) -> Self {
        Self {
            slots: SlotCache::new(SlotCacheOptions {
                what: "path masks",
                bytes_per_pixel: 1,
                page_size: 2048,
                max_bytes: 64 << 20,
                max_page_size,
                max_pages,
            }),
            work_per_frame: DEFAULT_WORK,
            limit: WorkLimit::new(DEFAULT_WORK),
            too_expensive: HashSet::new(),
            postponed: 0,
            refused: 0,
            method: PathMethod::Auto,
            has_compute: false,
            computed_rows: 0,
        }
    }

    /// Call at the beginning of a frame, which may consist of several pictures.
    pub fn begin_frame(&mut self) {
        self.limit = WorkLimit::new(self.work_per_frame);
        self.postponed = 0;
        self.refused = 0;
        self.computed_rows = 0;
    }

    /// Finds or makes the masks of a path, filled or with a stroke. Together they
    /// cover everything that is visible, without overlapping. Large paths consist of
    /// several, so that those from before scrolling can be used again. Those that
    /// would take too much work are left out.
    ///
    /// `visible` is in device pixels.
    pub fn place(
        &mut self,
        path: &Path,
        stroke: Option<&Stroke>,
        transform: Affine,
        visible: Rect,
        mut found: impl FnMut(PlacedMask),
    ) -> Result<(), Error> {
        let Some(outline) = Outline::new(path, stroke, transform, visible) else {
            return Ok(());
        };
        let Outline { full, shown, .. } = outline;
        if outline.is_small() {
            self.rasterize(&outline, full, self.method)?.map(found);
            return Ok(());
        }
        // Cells are counted from the origin of the path. Each one is always made in the
        // same way, no matter which part of the path is visible.
        let size = MAX_FULL_SIZE as i32;
        let cells = |from: i32, to: i32| from.div_euclid(size)..=(to - 1).div_euclid(size);
        for y in cells(shown.top, shown.bottom) {
            for x in cells(shown.left, shown.right) {
                let (left, top) = (x * size, y * size);
                let end = |start: i32| start.saturating_add(size);
                let cell = PixelRect::new(left, top, end(left), end(top));
                if let Some(mask) =
                    self.rasterize(&outline, cell.intersection(full), self.method)?
                {
                    found(mask);
                }
            }
        }
        Ok(())
    }

    /// Like `place`, but always a single mask. That of a large path is cut to the
    /// visible part. `None` if there is none.
    pub fn place_whole(
        &mut self,
        path: &Path,
        transform: Affine,
        visible: Rect,
    ) -> Result<Option<PlacedMask>, Error> {
        let Some(outline) = Outline::new(path, None, transform, visible) else {
            return Ok(None);
        };
        let is_small = outline.is_small();
        // Which part is visible must not decide who makes the mask, because both round
        // differently.
        let (region, method) = if is_small {
            (outline.full, self.method)
        } else {
            (outline.shown, PathMethod::Cpu)
        };
        self.rasterize(&outline, region, method)
    }

    fn rasterize(
        &mut self,
        outline: &Outline<'_>,
        region: PixelRect,
        method: PathMethod,
    ) -> Result<Option<PlacedMask>, Error> {
        let Outline {
            path,
            stroke,
            relative,
            whole: (dx, dy),
            ..
        } = *outline;
        let Affine { a, b, c, d, e, f } = relative;
        let key = MaskKey {
            path_id: path.id(),
            stroke: stroke.map(StrokeKey::new),
            transform: [a, b, c, d, e, f].map(f32::to_bits),
            region,
        };
        let slot = match self.slots.get(&key) {
            Some(slot) => slot,
            None if self.too_expensive.contains(&key) => {
                self.refused += 1;
                return Ok(None);
            }
            None => {
                let had_everything = self.limit.left() >= self.work_per_frame;
                let mask = self.make(path, stroke, relative, region, method);
                let Some(mask) = mask else {
                    if had_everything {
                        if self.too_expensive.len() >= MAX_REMEMBERED {
                            self.too_expensive.clear();
                        }
                        self.too_expensive.insert(key);
                        self.refused += 1;
                        // Others should not suffer.
                        self.limit = WorkLimit::new(self.work_per_frame / 2);
                    } else {
                        self.postponed += 1;
                    }
                    return Ok(None);
                };
                let (width, height) = (region.width(), region.height());
                self.slots.get_or_insert(key, width, height, || mask)?
            }
        };
        let device = PixelRect::new(
            shift(region.left, dx),
            shift(region.top, dy),
            shift(region.right, dx),
            shift(region.bottom, dy),
        );
        Ok(Some(PlacedMask { device, slot }))
    }
}

impl MaskCache {
    #[cfg(test)]
    pub fn computed_rows(&self) -> u32 {
        self.computed_rows
    }

    /// `None` if that takes more work than is left for this frame.
    fn make(
        &mut self,
        path: &Path,
        stroke: Option<&Stroke>,
        transform: Affine,
        region: PixelRect,
        method: PathMethod,
    ) -> Option<Content> {
        let (width, height) = (region.width(), region.height());
        let is_worth_it = match method {
            PathMethod::Auto => u64::from(width) * u64::from(height) >= MIN_COMPUTED_AREA,
            PathMethod::Cpu => false,
            PathMethod::Gpu => true,
        };
        let rows = self.computed_rows + output_rows(height);
        let has_room = width <= MAX_WIDTH && rows <= MAX_COMPUTED_ROWS;
        if self.has_compute && is_worth_it && has_room {
            if let Some(tiles) = tile_path(path, stroke, transform, region, &self.limit) {
                self.computed_rows = rows;
                return Some(Content::Path(tiles));
            }
            if self.limit.is_spent() {
                return None;
            }
            // Too many edges in one place, or something that only the CPU can do.
        }
        path_mask_within(path, stroke, transform, region, &self.limit).map(Content::Pixels)
    }
}

/// A path and where it is. Rects are relative to `whole`.
struct Outline<'a> {
    path: &'a Path,
    stroke: Option<&'a Stroke>,
    /// Without the whole pixels of the translation, which do not affect the mask.
    relative: Affine,
    whole: (f64, f64),
    full: PixelRect,
    /// The visible part of `full`.
    shown: PixelRect,
}

impl<'a> Outline<'a> {
    /// `None` when nothing is visible.
    fn new(
        path: &'a Path,
        stroke: Option<&'a Stroke>,
        transform: Affine,
        visible: Rect,
    ) -> Option<Self> {
        let transform = snap_position(transform);
        let (dx, fraction_x) = split(transform.e);
        let (dy, fraction_y) = split(transform.f);
        let relative = Affine {
            e: fraction_x,
            f: fraction_y,
            ..transform
        };
        let visible = PixelRect::round_out(
            f64::from(visible.left) - dx,
            f64::from(visible.top) - dy,
            f64::from(visible.right) - dx,
            f64::from(visible.bottom) - dy,
        );
        let full = path_bounds(path, stroke, relative);
        let shown = full.intersection(visible);
        (!shown.is_empty()).then_some(Self {
            path,
            stroke,
            relative,
            whole: (dx, dy),
            full,
            shown,
        })
    }

    fn is_small(&self) -> bool {
        self.full.width() <= MAX_FULL_SIZE && self.full.height() <= MAX_FULL_SIZE
    }
}

/// Splits a position into whole pixels and a fraction.
fn split(position: f32) -> (f64, f32) {
    let position = f64::from(position);
    let whole = position.floor();
    (whole, (position - whole) as f32)
}

fn shift(value: i32, by: f64) -> i32 {
    (f64::from(value) + by) as i32
}

#[cfg(test)]
mod tests {
    use pwart_core::{FillRule, PathBuilder, Point};

    use super::*;

    const SCREEN: Rect = Rect::from_ltrb(0.0, 0.0, 800.0, 600.0);

    fn triangle(size: f32) -> Path {
        let mut builder = PathBuilder::new();
        builder
            .move_to(Point::new(0.0, 0.0))
            .line_to(Point::new(size, 0.0))
            .line_to(Point::new(0.0, size));
        builder.finish(FillRule::NonZero)
    }

    fn place(cache: &mut MaskCache, path: &Path, transform: Affine) -> Vec<PlacedMask> {
        let mut found = Vec::new();
        cache
            .place(path, None, transform, SCREEN, |mask| found.push(mask))
            .unwrap();
        found
    }

    #[test]
    fn whole_pixel_moves_reuse_the_mask() {
        let mut cache = MaskCache::new(8192, 16);
        let path = triangle(50.0);
        let mut place = |x, y| {
            let placed = place(&mut cache, &path, Affine::translate(x, y));
            (placed[0], cache.slots.misses)
        };
        let (first, _) = place(10.25, 20.5);
        let (scrolled, count) = place(10.25, -5.5);
        assert_eq!(scrolled.slot, first.slot);
        assert_eq!(count, 1);
        assert_eq!(first.device.top - scrolled.device.top, 26);
        let (_, count) = place(10.5, 20.5);
        assert_eq!(count, 2, "a different subpixel position needs a new mask");
    }

    #[test]
    fn large_paths_are_made_in_cells() {
        let mut cache = MaskCache::new(8192, 16);
        let path = triangle(5000.0);
        let at = |y| Affine::translate(-300.0, y);
        let devices: Vec<_> = place(&mut cache, &path, at(-600.0))
            .iter()
            .map(|mask| mask.device)
            .collect();
        let expected = [
            PixelRect::new(-300, -600, 724, 424),
            PixelRect::new(724, -600, 1748, 424),
            PixelRect::new(-300, 424, 724, 1448),
            PixelRect::new(724, 424, 1748, 1448),
        ];
        assert_eq!(devices, expected);
        place(&mut cache, &path, at(-900.0));
        assert_eq!(cache.slots.misses, 4, "nothing new came into view");
    }

    #[test]
    fn large_clips_are_cut_to_the_visible_part() {
        let mut cache = MaskCache::new(8192, 16);
        let path = triangle(1e6);
        let placed = cache.place_whole(&path, Affine::translate(-300.0, 0.0), SCREEN);
        assert_eq!(
            placed.unwrap().unwrap().device,
            PixelRect::new(0, 0, 800, 600)
        );
    }

    #[test]
    fn work_is_limited_per_frame() {
        let mut cache = MaskCache::new(8192, 16);
        let cost = |size: f32| {
            let limit = WorkLimit::new(1 << 40);
            let region = PixelRect::new(0, 0, size as i32, size as i32);
            path_mask_within(&triangle(size), None, Affine::IDENTITY, region, &limit);
            (1 << 40) - limit.left()
        };
        // Enough for two small ones, but not for three.
        cache.work_per_frame = cost(100.0) * 5 / 2;
        assert!(cost(600.0) > cache.work_per_frame);
        let small = [100.0; 3].map(triangle);
        let mut frame = |paths: &[Path]| {
            cache.begin_frame();
            let count = |path| place(&mut cache, path, Affine::IDENTITY).len();
            let drawn: usize = paths.iter().map(count).sum();
            (drawn, cache.postponed, cache.refused)
        };
        assert_eq!(frame(&small), (2, 1, 0));
        assert_eq!(frame(&small), (3, 0, 0), "the last one had to wait");
        // This one can never be drawn, but does not get in the way.
        let mixed = [triangle(600.0), triangle(100.0), triangle(100.0)];
        assert_eq!(frame(&mixed), (1, 1, 1));
        assert_eq!(frame(&mixed), (2, 0, 1));
        assert_eq!(frame(&mixed), (2, 0, 1));
    }

    #[test]
    fn invisible_paths_take_no_space() {
        let mut cache = MaskCache::new(8192, 16);
        for (x, y) in [(900.0, 0.0), (-60.0, 0.0), (0.0, 1e30), (-1e30, 0.0)] {
            let transform = Affine::translate(x, y);
            assert_eq!(place(&mut cache, &triangle(50.0), transform), []);
            let whole = cache.place_whole(&triangle(50.0), transform, SCREEN);
            assert_eq!(whole.unwrap(), None);
        }
        assert_eq!(cache.slots.page_count(), 0);
    }

    #[test]
    fn every_property_of_a_stroke_needs_its_own_mask() {
        let mut cache = MaskCache::new(8192, 16);
        let path = triangle(50.0);
        let base = Stroke::new(4.0);
        let strokes = [
            None,
            Some(base.clone()),
            Some(Stroke::new(5.0)),
            Some(base.clone().with_join(Join::Round)),
            Some(base.clone().with_cap(Cap::Round)),
            Some(base.clone().with_miter_limit(1.0)),
            Some(base.clone().with_dash(&[3.0, 3.0], 0.0)),
            Some(base.clone().with_dash(&[3.0, 3.0], 1.0)),
            Some(base.with_dash(&[3.0, 4.0], 0.0)),
        ];
        for _ in 0..2 {
            for stroke in &strokes {
                let transform = Affine::translate(20.0, 20.0);
                cache
                    .place(&path, stroke.as_ref(), transform, SCREEN, |_| {})
                    .unwrap();
            }
        }
        assert_eq!(cache.slots.misses, strokes.len());
    }
}
