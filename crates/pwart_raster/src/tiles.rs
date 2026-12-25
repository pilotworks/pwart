//! Sorts the edges of a path into small tiles, so that the GPU can compute the coverage
//! of every tile on its own. See `coverage.wgsl` in pwart_gpu for the other half.
//!
//! For a pixel, the winding number is what matters: how often the path goes around it.
//! It changes whenever one crosses an edge. So a tile needs to know
//!
//! - the winding number at its top left corner,
//! - the edges inside of it, and
//! - where edges cross its left side, because the winding number changes there on the way
//!   down.
//!
//! Every edge is followed from tile to tile. The decision which side it leaves a tile
//! through is made only once, and both neighbors get the same coordinates. Rounding can
//! therefore move an edge a little, but never leave a gap that fills a whole row.

use pwart_core::{Affine, FillRule, Path, Stroke};

use crate::{WorkLimit, flatten::flatten_until, mask::PixelRect, stroke::stroke_lines};

/// Width and height of a tile in pixels.
pub const TILE_SIZE: u32 = 16;

const SIZE: f64 = TILE_SIZE as f64;

/// With more in a single tile, the GPU would take too long. `coverage.wgsl` relies on it.
const MAX_EDGES_PER_TILE: u32 = 64;

/// A path that is ready for the GPU.
#[derive(Clone, Debug, PartialEq)]
pub struct TiledPath {
    pub rule: FillRule,
    /// Number of tiles next to each other.
    pub columns: u32,
    /// Row by row.
    pub tiles: Vec<PathTile>,
    /// Grouped by tile. Coordinates count from the corner of the tile.
    ///
    /// Either an edge, as x and y of both ends. Or, if the first number is negative, a
    /// place where the left side is crossed: y, and how the winding number changes from
    /// there on.
    pub edges: Vec<[f32; 4]>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PathTile {
    /// Index into `edges`.
    pub first: u32,
    pub count: u32,
    /// Winding number at the top left corner.
    pub winding: i32,
}

/// What an edge in a tile costs on the GPU, compared to a step on the CPU. Roughly.
const STEPS_PER_EDGE: usize = 32;

/// Sorts a path into tiles that cover `region`. `None` if that takes too much work, if a
/// tile has too many edges, or for a stroke that fills the path as well: the GPU counts only
/// one winding number.
pub fn tile_path(
    path: &Path,
    stroke: Option<&Stroke>,
    transform: Affine,
    region: PixelRect,
    limit: &WorkLimit,
) -> Option<TiledPath> {
    if stroke.is_some_and(|stroke| stroke.fills) {
        return None;
    }
    let mut binner = Binner::new(region.width(), region.height());
    let (left, top) = (f64::from(region.left), f64::from(region.top));
    let mut add = |a: [f64; 2], b: [f64; 2]| {
        limit.spend(1);
        let place = |[x, y]: [f64; 2]| [x - left, y - top];
        let steps = binner.add(place(a), place(b));
        limit.spend(steps);
    };
    match stroke {
        None => flatten_until(path, transform, &mut add, || limit.is_spent()),
        Some(stroke) => stroke_lines(path, stroke, transform, region, limit, &mut add),
    }
    if limit.is_spent() {
        return None;
    }
    let rule = match stroke {
        None => path.fill_rule(),
        Some(_) => FillRule::NonZero,
    };
    let tiled = binner.finish(rule)?;
    // Every pixel of a tile looks at all of its edges.
    limit.spend(STEPS_PER_EDGE * tiled.edges.len());
    (!limit.is_spent()).then_some(tiled)
}

struct Binner {
    columns: i32,
    rows: i32,
    /// Edges with the index of their tile, in any order.
    found: Vec<(u32, [f32; 4])>,
    /// For each tile, how the winding number at its corner differs from that of the tile
    /// to its left.
    changes: Vec<i32>,
}

impl Binner {
    fn new(width: u32, height: u32) -> Self {
        let (columns, rows) = (width.div_ceil(TILE_SIZE), height.div_ceil(TILE_SIZE));
        Self {
            columns: columns as i32,
            rows: rows as i32,
            found: Vec::new(),
            changes: vec![0; columns as usize * rows as usize],
        }
    }

    /// Follows an edge through the tiles. Returns the number of steps.
    ///
    /// Everything on the left of the tiles counts as one more column, and so on for the
    /// other sides. Edges there matter as well, because of the winding number.
    fn add(&mut self, a: [f64; 2], b: [f64; 2]) -> usize {
        if !a.into_iter().chain(b).all(f64::is_finite) {
            return 0;
        }
        let tile = |p: [f64; 2]| {
            // Casts saturate.
            let column = ((p[0] / SIZE).floor() as i32).clamp(-1, self.columns);
            let row = ((p[1] / SIZE).floor() as i32).clamp(-1, self.rows);
            [column, row]
        };
        let (mut at, end) = (tile(a), tile(b));
        if at[1] == end[1] && !(0..self.rows).contains(&at[1]) {
            return 0;
        }
        let steps = [end[0] - at[0], end[1] - at[1]].map(i32::signum);
        // Counting them makes sure that this ends, whatever rounding does.
        let mut left = [end[0] - at[0], end[1] - at[1]].map(i32::abs);
        let total = left[0] + left[1];
        let mut p = a;
        while left != [0, 0] {
            // The next side in each direction, and how far along the edge it is.
            let side = [0, 1].map(|i| f64::from(at[i] + i32::from(steps[i] > 0)) * SIZE);
            let distance = [0, 1].map(|i| {
                if left[i] == 0 {
                    f64::INFINITY
                } else {
                    ((side[i] - a[i]) / (b[i] - a[i])).clamp(0.0, 1.0)
                }
            });
            let axis = match left {
                [0, _] => 1,
                [_, 0] => 0,
                _ => usize::from(distance[1] < distance[0]),
            };
            let other = 1 - axis;
            let mut q = [0.0; 2];
            q[axis] = side[axis];
            q[other] = a[other] + (b[other] - a[other]) * distance[axis];
            self.push_edge(at, p, q);
            if axis == 0 {
                // Through the left side of the tile on the right.
                let column = at[0].max(at[0] + steps[0]);
                self.push_crossing([column, at[1]], q[1], -steps[0]);
            } else {
                // Through the top of the tile below. All corners on the right of this
                // place are on the other side of the edge now.
                let row = at[1].max(at[1] + steps[1]);
                self.change_winding(at[0] + 1, row, steps[1]);
            }
            at[axis] += steps[axis];
            left[axis] -= 1;
            p = q;
        }
        self.push_edge(at, p, b);
        total as usize
    }

    fn index(&self, [column, row]: [i32; 2]) -> Option<usize> {
        let is_inside = (0..self.columns).contains(&column) && (0..self.rows).contains(&row);
        is_inside.then(|| row as usize * self.columns as usize + column as usize)
    }

    fn push_edge(&mut self, tile: [i32; 2], p: [f64; 2], q: [f64; 2]) {
        let Some(index) = self.index(tile) else {
            return;
        };
        let local = |v: f64, tile: i32| (v - f64::from(tile) * SIZE).clamp(0.0, SIZE) as f32;
        let (y0, y1) = (local(p[1], tile[1]), local(q[1], tile[1]));
        // Horizontal edges have no area on their right.
        if y0 != y1 {
            let edge = [local(p[0], tile[0]), y0, local(q[0], tile[0]), y1];
            self.found.push((index as u32, edge));
        }
    }

    fn push_crossing(&mut self, tile: [i32; 2], y: f64, change: i32) {
        if let Some(index) = self.index(tile) {
            let y = (y - f64::from(tile[1]) * SIZE).clamp(0.0, SIZE);
            let crossing = [-1.0, y as f32, change as f32, 0.0];
            self.found.push((index as u32, crossing));
        }
    }

    /// For all corners of a row, from a column on.
    fn change_winding(&mut self, column: i32, row: i32, by: i32) {
        if let Some(index) = self.index([column, row]) {
            self.changes[index] += by;
        }
    }

    fn finish(self, rule: FillRule) -> Option<TiledPath> {
        let mut tiles = vec![PathTile::default(); self.changes.len()];
        for (tile, _) in &self.found {
            tiles[*tile as usize].count += 1;
        }
        // Two prefix sums: where the edges of each tile begin, and the winding numbers.
        let mut first = 0;
        for tile in &mut tiles {
            if tile.count > MAX_EDGES_PER_TILE {
                return None;
            }
            tile.first = first;
            first += tile.count;
            // Counts again below, while they are put into place.
            tile.count = 0;
        }
        let columns = self.columns as usize;
        let rows = tiles.chunks_exact_mut(columns);
        for (tiles, changes) in rows.zip(self.changes.chunks_exact(columns)) {
            let mut winding = 0;
            for (tile, change) in tiles.iter_mut().zip(changes) {
                winding += change;
                tile.winding = winding;
            }
        }
        let mut edges = vec![[0.0; 4]; self.found.len()];
        for (tile, edge) in self.found {
            let tile = &mut tiles[tile as usize];
            edges[(tile.first + tile.count) as usize] = edge;
            tile.count += 1;
        }
        Some(TiledPath {
            rule,
            columns: self.columns as u32,
            tiles,
            edges,
        })
    }
}

#[cfg(test)]
mod tests {
    use pwart_core::{PathBuilder, Point, Rect};
    use pwart_testing::{Random, random_path};

    use super::*;

    #[test]
    fn edges_that_are_not_finite_are_left_out() {
        let mut binner = Binner::new(64, 64);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(binner.add([bad, 3.0], [40.0, 60.0]), 0);
            assert_eq!(binner.add([5.0, 3.0], [40.0, bad]), 0);
        }
        // Finite, but the differences are not.
        binner.add([-f64::MAX, -f64::MAX], [f64::MAX, f64::MAX]);
        assert!(binner.finish(FillRule::NonZero).is_some());
    }

    fn tiled(path: &Path, region: PixelRect) -> Option<TiledPath> {
        let limit = WorkLimit::unlimited();
        tile_path(path, None, Affine::IDENTITY, region, &limit)
    }

    /// Winding number at a point, from the tile it is in.
    fn winding(path: &TiledPath, x: f32, y: f32) -> i32 {
        let size = TILE_SIZE as f32;
        let (column, row) = ((x / size) as u32, (y / size) as u32);
        let tile = path.tiles[(row * path.columns + column) as usize];
        let (x, y) = (x - column as f32 * size, y - row as f32 * size);
        let mut winding = tile.winding;
        for [x0, y0, x1, y1] in &path.edges[tile.first as usize..][..tile.count as usize] {
            if *x0 < 0.0 {
                winding += if *y0 <= y { *x1 as i32 } else { 0 };
            } else if y0.min(*y1) <= y && y < y0.max(*y1) {
                let at = x0 + (x1 - x0) * (y - y0) / (y1 - y0);
                winding += if at <= x {
                    (y1 - y0).signum() as i32
                } else {
                    0
                };
            }
        }
        winding
    }

    /// The same, from the definition.
    fn true_winding(path: &Path, x: f64, y: f64) -> i32 {
        let mut winding = 0;
        crate::flatten(path, Affine::IDENTITY, |a, b| {
            if a[1].min(b[1]) <= y && y < a[1].max(b[1]) {
                let at = a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]);
                winding += if at <= x {
                    (b[1] - a[1]).signum() as i32
                } else {
                    0
                };
            }
        });
        winding
    }

    #[test]
    fn winding_numbers_are_right_everywhere() {
        let mut random = Random::new(7);
        // Parts of the paths are outside on every side.
        let region = PixelRect::new(0, 0, 150, 90);
        let mut too_crowded = 0;
        for seed in 0..100 {
            let path = random_path(seed, 200.0, 140.0);
            let Some(tiles) = tiled(&path, region) else {
                too_crowded += 1;
                continue;
            };
            for _ in 0..200 {
                let (x, y) = (random.range(0.0, 150.0), random.range(0.0, 90.0));
                let expected = true_winding(&path, f64::from(x), f64::from(y));
                // Rounding decides for points right on an edge.
                let near = true_winding(&path, f64::from(x) + 1e-3, f64::from(y));
                if near == expected {
                    assert_eq!(winding(&tiles, x, y), expected, "seed {seed} at {x}, {y}");
                }
            }
        }
        assert!(too_crowded < 5, "{too_crowded} paths were not tested");
    }

    #[test]
    fn edges_exactly_on_the_sides_of_tiles_work() {
        let region = PixelRect::new(0, 0, 64, 64);
        for direction in [false, true] {
            for (from, to) in [(16.0, 48.0), (0.0, 64.0), (-16.0, 32.0), (8.0, 16.0)] {
                let corners = Rect::from_ltrb(from, from, to, to).corners();
                let mut builder = PathBuilder::new();
                let mut corners = corners.to_vec();
                if direction {
                    corners.reverse();
                }
                builder.move_to(corners[0]);
                corners[1..].iter().for_each(|p| {
                    builder.line_to(*p);
                });
                // Through the corners of tiles.
                builder.close().move_to(Point::new(0.0, 0.0));
                builder
                    .line_to(Point::new(64.0, 64.0))
                    .line_to(Point::new(64.0, 0.0));
                let path = builder.finish(FillRule::NonZero);
                let tiles = tiled(&path, region).unwrap();
                for i in 0..64 * 64 {
                    let (x, y) = ((i % 64) as f32 + 0.25, (i / 64) as f32 + 0.5);
                    let expected = true_winding(&path, f64::from(x), f64::from(y));
                    assert_eq!(winding(&tiles, x, y), expected, "{from} to {to}: {x}, {y}");
                }
            }
        }
    }

    #[test]
    fn far_away_edges_cost_little() {
        let mut binner = Binner::new(100, 100);
        assert_eq!(binner.add([-1e30, -5.0], [1e30, -5.0]), 0);
        assert!(binner.add([-1e30, -1e30], [1e30, 1e30]) < 30);
        assert!(binner.add([f64::from(f32::MAX), 5.0], [-1e9, 80.0]) < 30);
    }

    #[test]
    fn crowded_tiles_are_left_to_the_cpu() {
        let mut builder = PathBuilder::new();
        for i in 0..100 {
            builder.add_rect(Rect::from_xywh(2.0, i as f32 / 10.0, 5.0, 0.05));
        }
        let path = builder.finish(FillRule::NonZero);
        let region = PixelRect::new(0, 0, 32, 32);
        assert_eq!(tiled(&path, region), None);
    }
}
