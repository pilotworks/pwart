//! Remembers which part of a picture is on which tile. Pure CPU code: `renderer.rs`
//! draws the tiles, and `tile_pipeline.rs` puts them on the target.

use pwart_core::{Color, Picture, Rect};
use pwart_raster::PixelRect;

use crate::{
    bounds::RunBounds,
    damage::Items,
    filters::{device_rect, pixel_rect},
};

/// Width and height in pixels. Doubled for targets that would need too many.
const TILE_SIZE: i32 = 512;

/// More tiles than this at once would come close to the limit of 256 texture array
/// layers, with nothing left for those out of view.
const MAX_VISIBLE: i32 = 100;

/// Column and row in an endless grid. Tile (0, 0) begins at the origin of the
/// picture.
pub(crate) type Cell = (i32, i32);

/// What happened in the last frame that used a tile cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TileStats {
    /// Tiles that are visible.
    pub visible: usize,
    /// Those of them that had to be drawn, at least in part.
    pub drawn: usize,
    /// Pixels that were drawn again.
    pub pixels_drawn: u64,
}

struct Tile {
    cell: Option<Cell>,
    /// The part that does not show the current picture, in pixels of the picture.
    outdated: Rect,
    last_used: u64,
}

pub(crate) struct TileGrid {
    pub tile_size: i32,
    /// Indices are layers of the texture.
    tiles: Vec<Tile>,
    /// What the tiles show, except for the outdated parts.
    items: Option<Items>,
    background: Color,
    frame: u64,
    pub stats: TileStats,
}

/// A visible tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VisibleTile {
    pub layer: u32,
    /// Pixels of the picture that it holds.
    pub area: PixelRect,
}

impl TileGrid {
    pub fn new() -> Self {
        Self {
            tile_size: TILE_SIZE,
            tiles: Vec::new(),
            items: None,
            background: Color::TRANSPARENT,
            frame: 0,
            stats: TileStats::default(),
        }
    }

    /// Number of tiles there is room for.
    pub fn capacity(&self) -> usize {
        self.tiles.len()
    }

    /// Forgets the content of all tiles.
    pub fn clear(&mut self) {
        self.items = None;
        for tile in &mut self.tiles {
            tile.cell = None;
        }
    }

    /// Makes room for a view of the given size, wherever it is. Returns whether the
    /// texture for the tiles has to be replaced.
    pub fn reserve(&mut self, width: i32, height: i32, max_tiles: usize) -> bool {
        let count = |size: i32| (width / size + 2) * (height / size + 2);
        let mut tile_size = TILE_SIZE;
        while count(tile_size) > MAX_VISIBLE {
            tile_size *= 2;
        }
        let visible = count(tile_size) as usize;
        // As much again for going back to what was just visible.
        let wanted = (2 * visible).min(max_tiles);
        // Views that change their size all the time should not start over each time.
        let is_wasteful = self.tiles.len() > 4 * wanted;
        if tile_size == self.tile_size && self.tiles.len() >= visible && !is_wasteful {
            return false;
        }
        self.clear();
        self.tile_size = tile_size;
        self.tiles.clear();
        self.tiles.resize_with(wanted, || Tile {
            cell: None,
            outdated: Rect::default(),
            last_used: 0,
        });
        true
    }

    /// Finds out what changed since the last call, for all tiles.
    pub fn update(&mut self, picture: &Picture, background: Color, runs: &mut RunBounds) {
        if background != self.background {
            self.clear();
            self.background = background;
        }
        if let Some(items) = &self.items
            && items.picture.is_same(picture)
        {
            return;
        }
        let new = Items::new(picture, runs);
        if let Some(old) = &self.items {
            let size = self.tile_size;
            let mut used: Vec<&mut Tile> = Vec::new();
            let mut areas = Vec::new();
            for tile in &mut self.tiles {
                if let Some(cell) = tile.cell {
                    areas.push(device_rect(cell_area(cell, size)));
                    used.push(tile);
                }
            }
            for (tile, damage) in used.into_iter().zip(old.damage(&new, &areas)) {
                tile.outdated = join(tile.outdated, damage.round_out());
            }
        }
        self.items = Some(new);
    }

    /// Assigns a tile to every part of the picture that is visible. `view` is in
    /// pixels of the picture and must fit what was reserved.
    pub fn place(&mut self, view: PixelRect) -> Vec<VisibleTile> {
        self.frame += 1;
        self.stats = TileStats::default();
        let size = self.tile_size;
        let first = (view.left.div_euclid(size), view.top.div_euclid(size));
        let last = (
            (view.right - 1).div_euclid(size),
            (view.bottom - 1).div_euclid(size),
        );
        let cells = (first.1..=last.1).flat_map(|y| (first.0..=last.0).map(move |x| (x, y)));
        let cells: Vec<Cell> = cells.collect();
        // First those that exist, so that none of them is given away.
        let mut layers: Vec<Option<usize>> = Vec::new();
        for cell in &cells {
            let layer = self.tiles.iter().position(|t| t.cell == Some(*cell));
            if let Some(layer) = layer {
                self.tiles[layer].last_used = self.frame;
            }
            layers.push(layer);
        }
        let mut visible = Vec::new();
        for (cell, layer) in cells.into_iter().zip(layers) {
            let area = cell_area(cell, size);
            let layer = layer.or_else(|| {
                let tiles = self.tiles.iter().enumerate();
                let free = tiles.filter(|(_, tile)| tile.last_used < self.frame);
                let (layer, _) =
                    free.min_by_key(|(_, tile)| (tile.cell.is_some(), tile.last_used))?;
                self.tiles[layer] = Tile {
                    cell: Some(cell),
                    outdated: device_rect(area),
                    last_used: self.frame,
                };
                Some(layer)
            });
            if let Some(layer) = layer {
                visible.push(VisibleTile {
                    layer: layer as u32,
                    area,
                });
            }
        }
        self.stats.visible = visible.len();
        visible
    }

    /// Areas of the picture that have to be drawn, so that all of the given tiles are
    /// up to date. Neighbors are drawn together.
    pub fn outdated(&mut self, visible: &[VisibleTile]) -> Vec<PixelRect> {
        let mut areas: Vec<PixelRect> = Vec::new();
        for tile in visible {
            let outdated = pixel_rect(self.tiles[tile.layer as usize].outdated);
            let outdated = outdated.intersection(tile.area);
            if !outdated.is_empty() {
                self.stats.drawn += 1;
                areas.push(outdated);
            }
        }
        merge(&mut areas);
        self.stats.pixels_drawn = areas.iter().map(|a| pixel_count(*a)).sum();
        areas
    }

    /// What has to be drawn to get the right result in `area`: filters may read more.
    pub fn needed_for(&self, area: PixelRect) -> Rect {
        let area = device_rect(area);
        self.items.as_ref().map_or(area, |i| i.needed_for(area))
    }

    /// Call when the outdated parts of the given tiles have been drawn. Where
    /// something is still missing, they have to be drawn again.
    pub fn finish(&mut self, visible: &[VisibleTile], incomplete: &[PixelRect]) {
        for tile in visible {
            let parts = incomplete.iter().map(|area| area.intersection(tile.area));
            let parts = parts.filter(|part| !part.is_empty()).map(device_rect);
            self.tiles[tile.layer as usize].outdated = parts.fold(Rect::default(), join);
        }
    }
}

fn cell_area((x, y): Cell, size: i32) -> PixelRect {
    let (left, top) = (x.saturating_mul(size), y.saturating_mul(size));
    PixelRect::new(
        left,
        top,
        left.saturating_add(size),
        top.saturating_add(size),
    )
}

fn pixel_count(area: PixelRect) -> u64 {
    u64::from(area.width()) * u64::from(area.height())
}

fn join(a: Rect, b: Rect) -> Rect {
    match (a.is_empty(), b.is_empty()) {
        (_, true) => a,
        (true, false) => b,
        (false, false) => a.union(b),
    }
}

/// Joins rects as long as that adds hardly any pixels. Every rect costs a walk
/// through the whole picture, so a row of new tiles should be drawn at once.
fn merge(areas: &mut Vec<PixelRect>) {
    let mut index = 0;
    while index < areas.len() {
        let a = areas[index];
        let partner = (index + 1..areas.len()).find(|other| {
            let b = areas[*other];
            let sum = pixel_count(a) + pixel_count(b);
            // Tiny ones may be joined over a distance.
            pixel_count(union(a, b)) <= sum + sum / 8 + 4096
        });
        match partner {
            Some(other) => {
                let b = areas.swap_remove(other);
                areas[index] = union(a, b);
                // The larger one may now fit together with earlier ones.
                index = 0;
            }
            None => index += 1,
        }
    }
}

fn union(a: PixelRect, b: PixelRect) -> PixelRect {
    PixelRect::new(
        a.left.min(b.left),
        a.top.min(b.top),
        a.right.max(b.right),
        a.bottom.max(b.bottom),
    )
}

#[cfg(test)]
mod tests {
    use pwart_core::{Canvas, Paint};
    use pwart_testing::Random;

    use super::*;

    fn picture(x: f32) -> Picture {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(x, 10.0, 2.0, 20.0),
            &Paint::solid(Color::BLACK),
        );
        canvas.finish()
    }

    fn view(top: i32) -> PixelRect {
        PixelRect::new(0, top, 1000, top + 1000)
    }

    fn draw(grid: &mut TileGrid, view: PixelRect) -> Vec<PixelRect> {
        let visible = grid.place(view);
        let areas = grid.outdated(&visible);
        grid.finish(&visible, &[]);
        areas
    }

    #[test]
    fn scrolling_draws_only_new_rows() {
        let mut grid = TileGrid::new();
        let mut runs = RunBounds::default();
        grid.reserve(1000, 1000, 256);
        grid.update(&picture(5.0), Color::WHITE, &mut runs);
        let size = grid.tile_size;
        assert_eq!(
            draw(&mut grid, view(0)),
            [PixelRect::new(0, 0, 2 * size, 2 * size)]
        );
        assert_eq!(draw(&mut grid, view(0)), []);
        let row = PixelRect::new(0, 2 * size, 2 * size, 3 * size);
        assert_eq!(draw(&mut grid, view(100)), [row]);
        for top in 101..=2 * size - 1000 + size {
            assert_eq!(draw(&mut grid, view(top)), [], "at {top}");
        }
        // Still there.
        assert_eq!(draw(&mut grid, view(0)), []);
    }

    #[test]
    fn changes_are_remembered_for_tiles_out_of_view() {
        let mut grid = TileGrid::new();
        let mut runs = RunBounds::default();
        grid.reserve(1000, 1000, 256);
        grid.update(&picture(5.0), Color::WHITE, &mut runs);
        draw(&mut grid, view(0));
        draw(&mut grid, view(1024));
        grid.update(&picture(50.0), Color::WHITE, &mut runs);
        assert_eq!(draw(&mut grid, view(1024)), []);
        grid.update(&picture(90.0), Color::WHITE, &mut runs);
        let areas = draw(&mut grid, view(0));
        assert_eq!(areas.len(), 1);
        assert!(areas[0].left <= 5 && areas[0].right >= 92, "{areas:?}");
        assert!(
            areas[0].width() < 100 && areas[0].height() < 30,
            "{areas:?}"
        );
    }

    #[test]
    fn another_background_starts_over() {
        let mut grid = TileGrid::new();
        let mut runs = RunBounds::default();
        grid.reserve(1000, 1000, 256);
        grid.update(&picture(5.0), Color::WHITE, &mut runs);
        draw(&mut grid, view(0));
        grid.update(&picture(5.0), Color::BLACK, &mut runs);
        assert_eq!(draw(&mut grid, view(0)).len(), 1);
    }

    #[test]
    fn there_is_always_room_for_what_is_visible() {
        let mut random = Random::new(1);
        let mut grid = TileGrid::new();
        for _ in 0..300 {
            let mut size = || random.range(1.0, 9000.0) as i32;
            let (width, height) = (size(), size());
            grid.reserve(width, height, 256);
            assert!(grid.capacity() <= 256);
            let mut place = || random.range(-1e6, 1e6) as i32;
            let (left, top) = (place(), place());
            let view = PixelRect::new(left, top, left + width, top + height);
            let visible = grid.place(view);
            let covered: u64 = visible
                .iter()
                .map(|t| pixel_count(t.area.intersection(view)))
                .sum();
            assert_eq!(covered, pixel_count(view));
            let mut layers: Vec<_> = visible.iter().map(|t| t.layer).collect();
            layers.sort_unstable();
            layers.dedup();
            assert_eq!(layers.len(), visible.len(), "a tile was used twice");
        }
    }
}
