//! Finds or makes the coverage masks of paths. Glyphs are paths, too.

use pwart_core::{Affine, Cap, Join, Path, Rect, Stroke};
use pwart_raster::{PixelRect, path_bounds, path_mask, snap_position};

use crate::{
    Error,
    slots::{Slot, SlotCache, SlotCacheOptions},
};

/// Masks up to this size are rasterized as a whole, even if partly hidden, so
/// they can be reused after scrolling. Larger ones are cut to the visible part.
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
            numbers: numbers.into_iter().map(f32::to_bits).collect(),
        }
    }
}

pub(crate) struct MaskCache {
    pub slots: SlotCache<MaskKey>,
}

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
        }
    }

    /// Finds or makes the mask of a path, filled or with a stroke. `None` when it is not visible.
    ///
    /// `visible` is in device pixels and must be on the target.
    pub fn place(
        &mut self,
        path: &Path,
        stroke: Option<&Stroke>,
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
        let full = path_bounds(path, stroke, relative);
        let shown = full.intersection(visible);
        if shown.is_empty() {
            return Ok(None);
        }
        let is_small = full.width() <= MAX_FULL_SIZE && full.height() <= MAX_FULL_SIZE;
        let region = if is_small { full } else { shown };

        let Affine { a, b, c, d, e, f } = relative;
        let key = MaskKey {
            path_id: path.id(),
            stroke: stroke.map(StrokeKey::new),
            transform: [a, b, c, d, e, f].map(f32::to_bits),
            region,
        };
        let slot = self
            .slots
            .get_or_insert(key, region.width(), region.height(), || {
                path_mask(path, stroke, relative, region)
            })?;
        let device = PixelRect::new(
            shift(region.left, dx),
            shift(region.top, dy),
            shift(region.right, dx),
            shift(region.bottom, dy),
        );
        Ok(Some(PlacedMask { device, slot }))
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

    #[test]
    fn whole_pixel_moves_reuse_the_mask() {
        let mut cache = MaskCache::new(8192, 16);
        let path = triangle(50.0);
        let mut place = |x, y| {
            let placed = cache.place(&path, None, Affine::translate(x, y), SCREEN);
            (placed.unwrap().unwrap(), cache.slots.misses)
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
        let placed = cache.place(&path, None, Affine::translate(-300.0, 0.0), SCREEN);
        assert_eq!(
            placed.unwrap().unwrap().device,
            PixelRect::new(0, 0, 800, 600)
        );
    }

    #[test]
    fn invisible_paths_take_no_space() {
        let mut cache = MaskCache::new(8192, 16);
        for (x, y) in [(900.0, 0.0), (-60.0, 0.0), (0.0, 1e30), (-1e30, 0.0)] {
            let placed = cache.place(&triangle(50.0), None, Affine::translate(x, y), SCREEN);
            assert_eq!(placed.unwrap(), None);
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
                    .place(&path, stroke.as_ref(), transform, SCREEN)
                    .unwrap();
            }
        }
        assert_eq!(cache.slots.misses, strokes.len());
    }
}
