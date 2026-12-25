//! Hands out space in an atlas and remembers what is where. Pure CPU code:
//! `atlas.rs` carries out the uploads.

use std::{collections::HashMap, hash::Hash};

use pwart_raster::TiledPath;

use crate::Error;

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
    pub content: Content,
}

/// Where the pixels come from.
pub(crate) enum Content {
    Pixels(Vec<u8>),
    /// A mask that the GPU has to compute.
    Path(TiledPath),
}

#[derive(Clone, Copy)]
pub(crate) struct SlotCacheOptions {
    /// Used in errors.
    pub what: &'static str,
    pub bytes_per_pixel: u32,
    /// Width and height of a page, unless a single slot needs more.
    pub page_size: u32,
    /// Old pages are reused instead of adding more than this.
    pub max_bytes: u64,
    /// Limits of the device.
    pub max_page_size: u32,
    pub max_pages: u32,
}

/// Space is freed page by page: whatever was used least recently makes room, but
/// never anything that the current frame uses.
pub(crate) struct SlotCache<K> {
    options: SlotCacheOptions,
    page_size: u32,
    pages: Vec<Page>,
    slots: HashMap<K, Slot>,
    frame: u64,
    /// Stay here until the atlas takes them, even if a frame fails in between.
    pub uploads: Vec<Upload>,
    /// Changes whenever all earlier slots become invalid.
    pub generation: u64,
    /// Slots filled during the current frame.
    pub misses: usize,
}

impl<K: Eq + Hash> SlotCache<K> {
    pub fn new(options: SlotCacheOptions) -> Self {
        Self {
            page_size: options.page_size.min(options.max_page_size),
            options,
            pages: Vec::new(),
            slots: HashMap::new(),
            frame: 0,
            uploads: Vec::new(),
            generation: 0,
            misses: 0,
        }
    }

    pub fn page_size(&self) -> u32 {
        self.page_size
    }

    pub fn page_count(&self) -> u32 {
        self.pages.len() as u32
    }

    pub fn upload_bytes(&self) -> u64 {
        let size = |upload: &Upload| match &upload.content {
            Content::Pixels(data) => data.len() as u64,
            // Counted when they are computed.
            Content::Path(_) => 0,
        };
        self.uploads.iter().map(size).sum()
    }

    /// Call before the first use in a frame. Slots handed out in this frame stay
    /// valid until its end.
    pub fn begin_frame(&mut self) {
        // One busy frame may have needed more than the limit. Give the memory
        // back once that is over.
        let is_enlarged = self.page_size > self.options.page_size;
        let in_use = self.pages.iter().filter(|p| p.last_used == self.frame);
        let is_mostly_idle = in_use.count() * 2 <= self.pages.len();
        if self.bytes(self.pages.len()) > self.options.max_bytes && (is_enlarged || is_mostly_idle)
        {
            self.reset();
        }
        self.frame += 1;
        self.misses = 0;
    }

    /// The slot for `key`, if it is filled.
    pub fn get(&mut self, key: &K) -> Option<Slot> {
        let slot = *self.slots.get(key)?;
        self.pages[slot.page as usize].last_used = self.frame;
        Some(slot)
    }

    /// Finds the slot for `key`, or fills a new one with the result of `make`.
    pub fn get_or_insert(
        &mut self,
        key: K,
        width: u32,
        height: u32,
        make: impl FnOnce() -> Content,
    ) -> Result<Slot, Error> {
        if let Some(slot) = self.get(&key) {
            return Ok(slot);
        }
        let slot = self.allocate(width, height)?;
        self.pages[slot.page as usize].last_used = self.frame;
        self.uploads.push(Upload {
            slot,
            width,
            height,
            content: make(),
        });
        self.misses += 1;
        self.slots.insert(key, slot);
        Ok(slot)
    }

    fn allocate(&mut self, width: u32, height: u32) -> Result<Slot, Error> {
        let largest = width.max(height);
        let max = self.options.max_page_size;
        if largest > max {
            return Err(Error::InvalidSize { width, height, max });
        }
        if largest > self.page_size {
            // Existing slots stay where they are; the pages just get larger.
            self.page_size = largest.next_power_of_two().min(max);
        }
        // The newest pages are the most likely to have room.
        for (index, page) in self.pages.iter_mut().enumerate().rev() {
            if let Some(slot) = page.allocate(index, width, height, self.page_size) {
                return Ok(slot);
            }
        }
        let index = self.make_page()?;
        // A page without any slots has room for everything up to its size.
        self.pages[index]
            .allocate(index, width, height, self.page_size)
            .ok_or(Error::InvalidSize { width, height, max })
    }

    /// Index of an empty page: a new one, or the least recently used.
    fn make_page(&mut self) -> Result<usize, Error> {
        let count = self.pages.len();
        let is_within_budget = self.bytes(count + 1) <= self.options.max_bytes;
        let can_add = count < self.options.max_pages as usize;
        if !is_within_budget || !can_add {
            let candidates = self.pages.iter().enumerate();
            let oldest = candidates
                .filter(|(_, page)| page.last_used < self.frame)
                .min_by_key(|(_, page)| page.last_used);
            if let Some((index, _)) = oldest {
                self.slots.retain(|_, slot| slot.page as usize != index);
                self.pages[index] = Page::default();
                return Ok(index);
            }
        }
        // Everything is needed right now, so the budget has to wait.
        if !can_add {
            return Err(Error::PictureTooLarge {
                what: self.options.what,
                size: self.bytes(count + 1),
                max: self.bytes(count),
            });
        }
        self.pages.push(Page::default());
        Ok(count)
    }

    fn bytes(&self, pages: usize) -> u64 {
        let pixels = u64::from(self.page_size).pow(2) * pages as u64;
        pixels * u64::from(self.options.bytes_per_pixel)
    }

    /// Forgets everything.
    pub fn reset(&mut self) {
        self.page_size = self.options.page_size.min(self.options.max_page_size);
        self.pages.clear();
        self.slots.clear();
        self.uploads.clear();
        self.generation += 1;
    }
}

/// Packs rectangles into rows, called shelves, of similar height.
///
/// Slots need no border: the shader reads single texels and never filters across
/// the edge of a slot.
#[derive(Default)]
struct Page {
    shelves: Vec<Shelf>,
    /// Frame in which any slot was used last.
    last_used: u64,
}

struct Shelf {
    y: u32,
    height: u32,
    /// Where the free part begins.
    x: u32,
}

impl Page {
    fn allocate(&mut self, page: usize, width: u32, height: u32, size: u32) -> Option<Slot> {
        let slot = |x, y| {
            let page = page as u32;
            Some(Slot { page, x, y })
        };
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
            return slot(x, shelf.y);
        }
        if !fits_new {
            return None;
        }
        self.shelves.push(Shelf {
            y: end,
            height: new_height,
            x: width,
        });
        slot(0, end)
    }
}

#[cfg(test)]
mod tests {
    use pwart_raster::PixelRect;
    use pwart_testing::Random;

    use super::*;

    const OPTIONS: SlotCacheOptions = SlotCacheOptions {
        what: "test slots",
        bytes_per_pixel: 1,
        page_size: 64,
        max_bytes: 64 * 64 * 3,
        max_page_size: 1024,
        max_pages: 5,
    };

    /// Slots of 32 x 32: four fit on a page.
    fn quarter(cache: &mut SlotCache<u32>, key: u32) -> Result<Slot, Error> {
        cache.get_or_insert(key, 32, 32, || Content::Pixels(vec![0; 32 * 32]))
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
            let Some(Slot { x, y, .. }) = page.allocate(0, w, h, 512) else {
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
    fn the_least_recently_used_page_makes_room() {
        let mut cache = SlotCache::new(OPTIONS);
        // Three full pages, one per frame.
        for frame in 0..3 {
            cache.begin_frame();
            for i in 0..4 {
                assert_eq!(quarter(&mut cache, frame * 4 + i).unwrap().page, frame);
            }
        }
        // Using the first page again leaves the second as the oldest.
        cache.begin_frame();
        quarter(&mut cache, 0).unwrap();
        assert_eq!(quarter(&mut cache, 100).unwrap().page, 1);
        assert_eq!(cache.page_count(), 3);
        assert_eq!(cache.misses, 1);
        // The others are still there, what was on the second page is not.
        for key in [1, 2, 3, 8, 9, 10, 11] {
            quarter(&mut cache, key).unwrap();
        }
        assert_eq!(cache.misses, 1);
        quarter(&mut cache, 4).unwrap();
        assert_eq!(cache.misses, 2);
    }

    #[test]
    fn slots_of_the_current_frame_are_never_taken_away() {
        let mut cache = SlotCache::new(OPTIONS);
        cache.begin_frame();
        // Five pages: more than the budget, but all needed at once.
        let slots: Vec<Slot> = (0..20).map(|i| quarter(&mut cache, i).unwrap()).collect();
        for (i, slot) in slots.iter().enumerate() {
            assert!(!slots[..i].contains(slot));
        }
        let error = quarter(&mut cache, 20);
        assert!(matches!(error, Err(Error::PictureTooLarge { .. })));
        // The same again costs nothing, and the pages stay.
        cache.begin_frame();
        for (i, slot) in slots.iter().enumerate() {
            assert_eq!(quarter(&mut cache, i as u32).unwrap(), *slot);
        }
        assert_eq!((cache.misses, cache.page_count()), (0, 5));
        // Then less is needed, and the memory is given back.
        cache.begin_frame();
        quarter(&mut cache, 0).unwrap();
        let before = cache.generation;
        cache.begin_frame();
        assert_eq!(cache.page_count(), 0);
        assert_ne!(cache.generation, before);
    }

    #[test]
    fn pages_grow_for_large_slots_and_shrink_again() {
        let mut cache = SlotCache::new(OPTIONS);
        cache.begin_frame();
        let small = quarter(&mut cache, 1).unwrap();
        let large = cache
            .get_or_insert(2, 300, 10, || Content::Pixels(Vec::new()))
            .unwrap();
        assert_eq!(cache.page_size(), 512);
        assert_ne!(small, large);
        assert_eq!(quarter(&mut cache, 1).unwrap(), small);
        cache.begin_frame();
        assert_eq!(cache.page_size(), 64);
        let error = cache.get_or_insert(3, 1025, 1, || Content::Pixels(Vec::new()));
        assert!(matches!(error, Err(Error::InvalidSize { .. })));
    }

    /// Frames that each need something new must not add up.
    #[test]
    fn memory_stays_within_the_budget_over_time() {
        let mut cache = SlotCache::new(OPTIONS);
        for frame in 0..100 {
            cache.begin_frame();
            for i in 0..6 {
                quarter(&mut cache, frame * 6 + i).unwrap();
            }
            assert!(cache.page_count() <= 3);
            assert!(cache.slots.len() <= 12);
        }
    }
}
