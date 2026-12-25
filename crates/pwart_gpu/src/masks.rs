//! Remembers coverage masks of paths and where they are in the atlas. Pure CPU
//! code: `atlas.rs` carries out the uploads.

use std::collections::HashMap;

use pwart_core::{Affine, Path, Rect};
use pwart_raster::{PixelRect, fill_mask, path_bounds, snap_position};

use crate::Error;

/// Width and height of a page, unless a single mask needs more.
const PAGE_SIZE: u32 = 2048;

/// Masks up to this size are rasterized as a whole, even if partly hidden, so
/// they can be reused after scrolling. Larger ones are cut to the visible part.
const MAX_FULL_SIZE: u32 = 1024;

/// Once the pages take up more than this, the next frame starts over.
const MAX_BYTES: u64 = 64 << 20;

/// Where a mask is, in the atlas and on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlacedMask {
    /// Device pixels it covers. Has the size of the mask.
    pub device: PixelRect,
    pub slot: Slot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Slot {
    pub page: u32,
    pub x: u32,
    pub y: u32,
}

/// Pixels waiting to be copied into the atlas.
pub(crate) struct Upload {
    pub slot: Slot,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Everything the pixels of a mask depend on. Moving by whole pixels keeps all
/// of it the same.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    path_id: u64,
    /// Bits of the matrix and of the fractional part of the translation.
    transform: [u32; 6],
    /// Relative to the whole part of the translation.
    region: PixelRect,
}

pub(crate) struct MaskCache {
    max_page_size: u32,
    max_pages: u32,
    page_size: u32,
    pages: Vec<Page>,
    slots: HashMap<Key, Slot>,
    /// Stay here until the atlas takes them, even if a frame fails in between.
    pub uploads: Vec<Upload>,
    /// Changes whenever all earlier slots become invalid.
    pub generation: u64,
    /// Masks rasterized for the current frame.
    pub rasterized: usize,
}

impl MaskCache {
    pub fn new(max_page_size: u32, max_pages: u32) -> Self {
        Self {
            max_page_size,
            max_pages,
            page_size: PAGE_SIZE.min(max_page_size),
            pages: Vec::new(),
            slots: HashMap::new(),
            uploads: Vec::new(),
            generation: 0,
            rasterized: 0,
        }
    }

    pub fn page_size(&self) -> u32 {
        self.page_size
    }

    pub fn page_count(&self) -> u32 {
        self.pages.len() as u32
    }

    /// Call before the first `place` of a frame. Slots handed out in this frame
    /// stay valid until its end.
    pub fn begin_frame(&mut self) {
        self.rasterized = 0;
        let bytes = u64::from(self.page_size).pow(2) * self.pages.len() as u64;
        if bytes > MAX_BYTES {
            self.reset();
        }
    }

    /// Forgets everything.
    fn reset(&mut self) {
        self.page_size = PAGE_SIZE.min(self.max_page_size);
        self.pages.clear();
        self.slots.clear();
        self.uploads.clear();
        self.generation += 1;
    }

    /// Finds or makes the mask of a path. `None` when it is not visible.
    ///
    /// `visible` is in device pixels and must be on the target.
    pub fn place(
        &mut self,
        path: &Path,
        transform: Affine,
        visible: Rect,
    ) -> Result<Option<PlacedMask>, Error> {
        // Split the translation, so that whole pixels do not affect the mask.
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
        let full = path_bounds(path, relative);
        let shown = full.intersection(visible);
        if shown.is_empty() {
            return Ok(None);
        }
        let is_small = full.width() <= MAX_FULL_SIZE && full.height() <= MAX_FULL_SIZE;
        let region = if is_small { full } else { shown };

        let Affine { a, b, c, d, e, f } = relative;
        let key = Key {
            path_id: path.id(),
            transform: [a, b, c, d, e, f].map(f32::to_bits),
            region,
        };
        let slot = if let Some(slot) = self.slots.get(&key) {
            *slot
        } else {
            let (width, height) = (region.width(), region.height());
            let slot = self.allocate(width, height)?;
            self.uploads.push(Upload {
                slot,
                width,
                height,
                data: fill_mask(path, relative, region),
            });
            self.rasterized += 1;
            self.slots.insert(key, slot);
            slot
        };
        let device = PixelRect::new(
            shift(region.left, dx),
            shift(region.top, dy),
            shift(region.right, dx),
            shift(region.bottom, dy),
        );
        Ok(Some(PlacedMask { device, slot }))
    }

    fn allocate(&mut self, width: u32, height: u32) -> Result<Slot, Error> {
        let largest = width.max(height);
        if largest > self.max_page_size {
            return Err(Error::InvalidSize {
                width,
                height,
                max: self.max_page_size,
            });
        }
        if largest > self.page_size {
            // Existing slots stay where they are; the pages just get larger.
            self.page_size = largest.next_power_of_two().min(self.max_page_size);
        }
        // Older pages are usually full, so start with the newest.
        for (index, page) in self.pages.iter_mut().enumerate().rev() {
            if let Some((x, y)) = page.allocate(width, height, self.page_size) {
                let page = index as u32;
                return Ok(Slot { page, x, y });
            }
        }
        if self.page_count() == self.max_pages {
            return Err(Error::PictureTooLarge {
                what: "path masks",
                size: (u64::from(self.max_pages) + 1) * u64::from(self.page_size).pow(2),
                max: u64::from(self.max_pages) * u64::from(self.page_size).pow(2),
            });
        }
        let mut page = Page::default();
        let position = page.allocate(width, height, self.page_size);
        self.pages.push(page);
        let (x, y) = position.unwrap_or_default();
        Ok(Slot {
            page: self.page_count() - 1,
            x,
            y,
        })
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

/// Packs rectangles into rows, called shelves, of similar height.
///
/// Slots need no border: the shader reads single texels and never filters.
#[derive(Default)]
struct Page {
    shelves: Vec<Shelf>,
}

struct Shelf {
    y: u32,
    height: u32,
    /// Where the free part begins.
    x: u32,
}

impl Page {
    fn allocate(&mut self, width: u32, height: u32, size: u32) -> Option<(u32, u32)> {
        let end = self.shelves.last().map_or(0, |s| s.y + s.height);
        // Rounding up lets slightly different heights share a shelf.
        let new_height = height.next_multiple_of(8).min(size);
        let fits_new = width <= size && end + new_height <= size;

        let fitting = self
            .shelves
            .iter_mut()
            .filter(|s| height <= s.height && s.x + width <= size);
        let best = fitting.min_by_key(|s| s.height);
        // A much taller shelf is only used when there is no room for a new one.
        if let Some(shelf) = best.filter(|s| !fits_new || s.height <= 2 * new_height) {
            let x = shelf.x;
            shelf.x += width;
            return Some((x, shelf.y));
        }
        if !fits_new {
            return None;
        }
        self.shelves.push(Shelf {
            y: end,
            height: new_height,
            x: width,
        });
        Some((0, end))
    }
}

#[cfg(test)]
mod tests {
    use pwart_core::{FillRule, PathBuilder};
    use pwart_testing::Random;

    use super::*;

    const SCREEN: Rect = Rect::from_ltrb(0.0, 0.0, 800.0, 600.0);

    fn triangle(size: f32) -> Path {
        use pwart_core::Point;
        let mut builder = PathBuilder::new();
        builder
            .move_to(Point::new(0.0, 0.0))
            .line_to(Point::new(size, 0.0))
            .line_to(Point::new(0.0, size));
        builder.finish(FillRule::NonZero)
    }

    #[test]
    fn slots_never_overlap() {
        let mut random = Random::new(1);
        let mut page = Page::default();
        let mut taken: Vec<PixelRect> = Vec::new();
        for _ in 0..5000 {
            let (w, h) = (
                random.range(1.0, 60.0) as u32,
                random.range(1.0, 60.0) as u32,
            );
            let Some((x, y)) = page.allocate(w, h, 512) else {
                continue;
            };
            assert!(x + w <= 512 && y + h <= 512);
            let [l, t, r, b] = [x, y, x + w, y + h].map(|v| v as i32);
            let slot = PixelRect::new(l, t, r, b);
            assert!(
                taken
                    .iter()
                    .all(|other| other.intersection(slot).is_empty())
            );
            taken.push(slot);
        }
        let area: u32 = taken.iter().map(|s| s.width() * s.height()).sum();
        let used = f64::from(area) / f64::from(512 * 512);
        assert!(used > 0.7, "only {used:.2} of the page is used");
    }

    #[test]
    fn whole_pixel_moves_reuse_the_mask() {
        let mut cache = MaskCache::new(8192, 16);
        let path = triangle(50.0);
        let mut place = |x, y| {
            let placed = cache.place(&path, Affine::translate(x, y), SCREEN);
            (placed.unwrap().unwrap(), cache.rasterized)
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
    fn large_paths_are_cut_to_the_visible_part() {
        let mut cache = MaskCache::new(8192, 16);
        let path = triangle(1e6);
        let placed = cache.place(&path, Affine::translate(-300.0, 0.0), SCREEN);
        assert_eq!(
            placed.unwrap().unwrap().device,
            PixelRect::new(0, 0, 800, 600)
        );
    }

    #[test]
    fn invisible_paths_take_no_space() {
        let mut cache = MaskCache::new(8192, 16);
        for (x, y) in [(900.0, 0.0), (-60.0, 0.0), (0.0, 1e30), (-1e30, 0.0)] {
            let placed = cache.place(&triangle(50.0), Affine::translate(x, y), SCREEN);
            assert_eq!(placed.unwrap(), None);
        }
        assert_eq!(cache.page_count(), 0);
    }

    #[test]
    fn pages_grow_for_large_masks_and_shrink_after_a_reset() {
        let mut cache = MaskCache::new(8192, 16);
        let wide = Rect::from_ltrb(0.0, 0.0, 5000.0, 100.0);
        let place = |cache: &mut MaskCache| {
            cache
                .place(&triangle(6000.0), Affine::IDENTITY, wide)
                .unwrap()
                .unwrap()
        };
        assert_eq!(place(&mut cache).device.width(), 5000);
        assert_eq!(cache.page_size(), 8192);
        cache.reset();
        assert_eq!(cache.page_size(), PAGE_SIZE);
        assert_eq!(cache.page_count(), 0);
    }

    #[test]
    fn too_many_pages_are_an_error_and_too_many_bytes_a_reset() {
        let mut cache = MaskCache::new(PAGE_SIZE, 20);
        let fill_page = |cache: &mut MaskCache| {
            let screen = Rect::from_ltrb(0.0, 0.0, 2048.0, 2048.0);
            cache.place(&triangle(5000.0), Affine::IDENTITY, screen)
        };
        for _ in 0..20 {
            fill_page(&mut cache).unwrap();
        }
        let error = fill_page(&mut cache);
        assert!(matches!(error, Err(Error::PictureTooLarge { .. })));
        let before = cache.generation;
        cache.begin_frame();
        assert_ne!(cache.generation, before);
        fill_page(&mut cache).unwrap();
    }
}
