//! Finds out which pixels differ between two pictures, without drawing them.
//!
//! Pictures are recorded anew after every change, so most of their commands are
//! usually the same. For any area, the commands that touch it are compared from both
//! ends. Only what remains in the middle can look different.
//!
//! Comparing values instead of hashes costs little, because glyphs and images are
//! usually shared, and it can never be wrong.

use std::sync::Arc;

use pwart_core::{
    Affine, ColorRange, GlyphRun, Op, PaintId, Path, PathId, Picture, RRectId, Rect, StrokeId,
};
use pwart_raster::{DeviceFilter, PlacedLayer, device_filters};

use crate::{
    bounds::{Placement, RunBounds, op_bounds},
    filters::{device_rect, pixel_rect},
};

const NONE: u32 = u32::MAX;

/// With more filters inside of each other, or more that read what is below them, no
/// effort is made to find out what exactly they touch.
const MAX_FILTERS: usize = 64;

const EVERYWHERE: Rect = Rect::from_ltrb(f32::MIN, f32::MIN, f32::MAX, f32::MAX);

/// The commands of a picture that draw, with everything that has an influence on
/// them.
pub(crate) struct Items {
    pub picture: Picture,
    items: Vec<Item>,
    clips: Vec<ClipNode>,
    layers: Vec<LayerNode>,
    backdrops: Vec<Backdrop>,
}

/// A command that draws, or the beginning of a layer.
#[derive(Clone, Copy)]
struct Item {
    /// Index into the commands of the picture.
    op: u32,
    transform: Affine,
    /// The innermost clip inside of the current layer.
    clip: u32,
    layer: u32,
    /// Contains every device pixel that depends on this item.
    bounds: Rect,
}

struct ClipNode {
    op: u32,
    transform: Affine,
    parent: u32,
}

struct LayerNode {
    /// Where the layer begins. Has the state outside of it.
    item: Item,
    filters: Vec<DeviceFilter>,
    /// Set if the layer is turned in space: where it is then.
    placed: Option<Rect>,
    /// Pixels that the clips around the layer let through, and those around all
    /// layers up to `next`.
    visible: Rect,
    /// The closest layer further out that has filters.
    next: u32,
}

struct OpenLayer {
    /// Index of the item that stands for the layer.
    item: usize,
    /// Of everything inside so far.
    bounds: Rect,
}

/// A filter that reads what is below it.
struct Backdrop {
    reads: Rect,
    changes: Rect,
}

#[derive(Clone, Copy)]
struct State {
    placement: Placement,
    clip: u32,
    clip_bounds: Rect,
    layer: u32,
}

impl Items {
    pub fn new(picture: &Picture, runs: &mut RunBounds) -> Self {
        let mut this = Self {
            picture: picture.clone(),
            items: Vec::new(),
            clips: Vec::new(),
            layers: Vec::new(),
            backdrops: Vec::new(),
        };
        let mut state = State {
            placement: Placement::new(Affine::IDENTITY),
            clip: NONE,
            clip_bounds: EVERYWHERE,
            layer: NONE,
        };
        // Also remembers whether a layer began there.
        let mut saved: Vec<(State, bool)> = Vec::new();
        let mut open: Vec<OpenLayer> = Vec::new();
        // The innermost layer grows with everything in it.
        let grow = |open: &mut [OpenLayer], bounds: Rect| {
            if let Some(layer) = open.last_mut() {
                layer.bounds = join(layer.bounds, bounds);
            }
        };
        for (index, op) in picture.ops().iter().enumerate() {
            let index = index as u32;
            match *op {
                Op::Save => saved.push((state, false)),
                Op::SaveLayer { bounds, paint } => {
                    let paint = &picture.layers()[paint.0 as usize];
                    let filters = device_filters(
                        &paint.filters,
                        state.placement.transform,
                        ColorRange::Standard,
                    );
                    // Some layers change pixels where they are empty.
                    let changes_everything = !paint.blend.ignores_transparent_source()
                        || filters.iter().any(DeviceFilter::fills_transparent);
                    let item = Item {
                        op: index,
                        transform: state.placement.transform,
                        clip: state.clip,
                        layer: state.layer,
                        bounds: if changes_everything {
                            this.outside(state.layer, state.clip_bounds)
                        } else {
                            Rect::default()
                        },
                    };
                    saved.push((state, true));
                    open.push(OpenLayer {
                        item: this.items.len(),
                        bounds: item.bounds,
                    });
                    this.items.push(item);
                    let (visible, next) = match this.layers.get(state.layer as usize) {
                        // Goes through both at once.
                        Some(outer) if outer.filters.is_empty() && outer.placed.is_none() => {
                            (state.clip_bounds.intersection(outer.visible), outer.next)
                        }
                        _ => (state.clip_bounds, state.layer),
                    };
                    this.layers.push(LayerNode {
                        item,
                        filters,
                        placed: None,
                        visible,
                        next,
                    });
                    state.layer = (this.layers.len() - 1) as u32;
                    state.clip = NONE;
                    state.clip_bounds = bounds.map_or(EVERYWHERE, |bounds| {
                        state
                            .placement
                            .transform
                            .map_rect_bounds(bounds)
                            .round_out()
                    });
                }
                Op::SaveLayer3d {
                    bounds,
                    matrix,
                    paint,
                } => {
                    let paint = &picture.layers()[paint.0 as usize];
                    let matrix = &picture.matrices()[matrix.0 as usize];
                    let transform = state.placement.transform;
                    let filters =
                        |to_layer| device_filters(&paint.filters, to_layer, ColorRange::Standard);
                    let placed = PlacedLayer::new(bounds, matrix, transform, filters, u32::MAX);
                    let (to_layer, content, area) = match &placed {
                        Some((p, _)) => (p.to_layer, device_rect(p.content), p.bounds_device),
                        None => (transform, Rect::default(), Rect::default()),
                    };
                    let item = Item {
                        op: index,
                        transform,
                        clip: state.clip,
                        layer: state.layer,
                        // Some layers change pixels where they are empty.
                        bounds: if !paint.blend.ignores_transparent_source()
                            || placed.is_some_and(|(_, filters)| {
                                filters.iter().any(DeviceFilter::fills_transparent)
                            }) {
                            this.outside(state.layer, area.intersection(state.clip_bounds))
                        } else {
                            Rect::default()
                        },
                    };
                    saved.push((state, true));
                    open.push(OpenLayer {
                        item: this.items.len(),
                        bounds: item.bounds,
                    });
                    this.items.push(item);
                    this.layers.push(LayerNode {
                        item,
                        filters: Vec::new(),
                        placed: Some(area),
                        visible: state.clip_bounds,
                        next: state.layer,
                    });
                    state.placement = Placement::new(to_layer);
                    state.layer = (this.layers.len() - 1) as u32;
                    state.clip = NONE;
                    state.clip_bounds = content;
                }
                Op::Restore => {
                    let Some((previous, ends_layer)) = saved.pop() else {
                        continue;
                    };
                    state = previous;
                    // Where a layer begins and ends matters for all of its content.
                    if ends_layer && let Some(layer) = open.pop() {
                        this.items[layer.item].bounds = layer.bounds;
                        grow(&mut open, layer.bounds);
                    }
                }
                Op::Concat(inner) => {
                    state.placement = Placement::new(inner.then(state.placement.transform));
                }
                Op::ClipRect(_) | Op::ClipRRect(_) | Op::ClipPath(_) => {
                    this.clips.push(ClipNode {
                        op: index,
                        transform: state.placement.transform,
                        parent: state.clip,
                    });
                    state.clip = (this.clips.len() - 1) as u32;
                    let bounds = clip_bounds(op, picture, state.placement.transform);
                    state.clip_bounds = state.clip_bounds.intersection(bounds);
                }
                _ => {
                    let Some(bounds) = op_bounds(op, picture, &state.placement, runs) else {
                        continue;
                    };
                    let visible = bounds.intersection(state.clip_bounds);
                    let changes = this.outside(state.layer, visible);
                    if changes.is_empty() {
                        continue;
                    }
                    if let Op::FilterBackdrop { .. } = op {
                        let reads = join(bounds, this.outside(state.layer, bounds));
                        this.backdrops.push(Backdrop { reads, changes });
                    }
                    grow(&mut open, changes);
                    this.items.push(Item {
                        op: index,
                        transform: state.placement.transform,
                        clip: state.clip,
                        layer: state.layer,
                        bounds: changes,
                    });
                }
            }
        }
        this
    }

    /// Pixels of the target that depend on some pixels of a layer.
    fn outside(&self, mut layer: u32, mut area: Rect) -> Rect {
        for step in 0.. {
            let Some(node) = self.layers.get(layer as usize) else {
                break;
            };
            if area.is_empty() {
                return Rect::default();
            }
            if step == MAX_FILTERS {
                return EVERYWHERE;
            }
            if let Some(placed) = node.placed {
                // Where exactly does not matter much: such layers are small or move anyway.
                area = placed.intersection(node.visible);
                layer = node.next;
                continue;
            }
            let mut pixels = pixel_rect(area);
            for filter in &node.filters {
                pixels = filter.reaches(pixels);
            }
            area = device_rect(pixels).intersection(node.visible);
            layer = node.next;
        }
        if area.is_empty() {
            Rect::default()
        } else {
            area
        }
    }

    /// `region`, and everything that has to be drawn along with it because a filter
    /// reads it.
    pub fn needed_for(&self, mut region: Rect) -> Rect {
        for backdrop in self.backdrops.iter().rev() {
            if backdrop.changes.intersects(region) {
                region = region.union(backdrop.reads.round_out());
            }
        }
        region
    }

    /// For each region, a rect with everything inside of it that looks different in
    /// `new`. Empty if nothing does.
    pub fn damage(&self, new: &Self, regions: &[Rect]) -> Vec<Rect> {
        if new.backdrops.len() > MAX_FILTERS {
            return regions.to_vec();
        }
        // What filters read matters, too, even if it is not in any of the regions.
        let reads = new.backdrops.iter().map(|b| b.reads);
        let areas: Vec<Rect> = regions.iter().copied().chain(reads).collect();
        let (before, after) = (self.touching(&areas), new.touching(&areas));
        let mut comparison = Comparison {
            old: self,
            new,
            equal_clips: vec![NONE; new.clips.len()],
            equal_layers: vec![NONE; new.layers.len()],
        };
        let mut damage: Vec<Rect> = (areas.iter().zip(before.iter().zip(&after)))
            .map(|(area, (before, after))| {
                let changed = comparison.changed(before, after);
                let changed = changed.intersection(*area);
                if changed.is_empty() {
                    Rect::default()
                } else {
                    changed
                }
            })
            .collect();
        // From the bottom to the top, since filters can read what others made.
        for (index, backdrop) in new.backdrops.iter().enumerate() {
            if damage[regions.len() + index].is_empty() {
                continue;
            }
            for (area, damage) in areas.iter().zip(&mut damage) {
                *damage = join(*damage, backdrop.changes.intersection(*area));
            }
        }
        damage.truncate(regions.len());
        damage
    }

    /// For each area, the items that have an effect there.
    fn touching(&self, areas: &[Rect]) -> Vec<Vec<u32>> {
        let mut lists = vec![Vec::new(); areas.len()];
        let all = areas.iter().copied().fold(Rect::default(), join);
        for (index, item) in self.items.iter().enumerate() {
            // Skips most of a long page.
            if !item.bounds.intersects(all) {
                continue;
            }
            for (area, list) in areas.iter().zip(&mut lists) {
                if item.bounds.intersects(*area) {
                    list.push(index as u32);
                }
            }
        }
        lists
    }
}

/// Like `union`, but an empty rect adds nothing.
fn join(a: Rect, b: Rect) -> Rect {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Rect::default(),
        (true, false) => b,
        (false, true) => a,
        (false, false) => a.union(b),
    }
}

/// Contains every pixel that a clip lets through.
fn clip_bounds(op: &Op, picture: &Picture, transform: Affine) -> Rect {
    let rect = match *op {
        Op::ClipRect(rect) => rect,
        Op::ClipRRect(id) => picture.rrects()[id.0 as usize].rect,
        Op::ClipPath(id) => picture.paths()[id.0 as usize].bounds(),
        _ => return EVERYWHERE,
    };
    let Some(inverse) = transform.inverse().filter(|_| !rect.is_empty()) else {
        return Rect::default();
    };
    let [dx, dy] = inverse.row_lengths();
    let bounds = transform.map_rect_bounds(rect.outset(dx, dy));
    if bounds.is_finite() {
        bounds.outset(1.0, 1.0)
    } else {
        EVERYWHERE
    }
}

struct Comparison<'a> {
    old: &'a Items,
    new: &'a Items,
    /// For each new clip, an old one that is known to be the same. Many items share
    /// theirs, and chains can be long.
    equal_clips: Vec<u32>,
    equal_layers: Vec<u32>,
}

impl Comparison<'_> {
    /// Bounds of everything between the common beginning and the common end of two
    /// lists of items.
    fn changed(&mut self, before: &[u32], after: &[u32]) -> Rect {
        let mut is_same = |old: &u32, new: &u32| {
            let old = self.old.items[*old as usize];
            let new = self.new.items[*new as usize];
            self.is_same_item(&old, &new)
        };
        let pairs = before.iter().zip(after);
        let start = pairs.take_while(|(old, new)| is_same(old, new)).count();
        let (before, after) = (&before[start..], &after[start..]);
        let pairs = before.iter().rev().zip(after.iter().rev());
        let end = pairs.take_while(|(old, new)| is_same(old, new)).count();
        let old = before[..before.len() - end].iter();
        let new = after[..after.len() - end].iter();
        let old = old.map(|i| self.old.items[*i as usize].bounds);
        let new = new.map(|i| self.new.items[*i as usize].bounds);
        old.chain(new).fold(Rect::default(), join)
    }

    fn is_same_item(&mut self, old: &Item, new: &Item) -> bool {
        old.transform == new.transform
            && old.bounds == new.bounds
            && self.is_same_op(old.op, new.op)
            && self.is_same_clip(old.clip, new.clip)
            && self.is_same_layer(old.layer, new.layer)
    }

    fn is_same_clip(&mut self, mut old: u32, mut new: u32) -> bool {
        let first = (old, new);
        while old != NONE && new != NONE && self.equal_clips[new as usize] != old {
            let (a, b) = (&self.old.clips[old as usize], &self.new.clips[new as usize]);
            if a.transform != b.transform || !self.is_same_op(a.op, b.op) {
                return false;
            }
            (old, new) = (a.parent, b.parent);
        }
        // Either both chains ended, or the loop stopped at a pair that is known to be
        // the same. `NONE` in the table means that nothing is known.
        if (old == NONE) != (new == NONE) {
            return false;
        }
        if first.1 != NONE {
            self.equal_clips[first.1 as usize] = first.0;
        }
        true
    }

    fn is_same_layer(&mut self, old: u32, new: u32) -> bool {
        // Not recursive: layers can be nested thousands of times.
        let (mut a, mut b) = (old, new);
        while a != NONE && b != NONE && self.equal_layers[b as usize] != a {
            let (x, y) = (
                self.old.layers[a as usize].item,
                self.new.layers[b as usize].item,
            );
            let is_same = x.transform == y.transform
                && self.is_same_op(x.op, y.op)
                && self.is_same_clip(x.clip, y.clip);
            if !is_same {
                return false;
            }
            (a, b) = (x.layer, y.layer);
        }
        if (a == NONE) != (b == NONE) {
            return false;
        }
        if new != NONE {
            self.equal_layers[new as usize] = old;
        }
        true
    }

    fn is_same_op(&self, old: u32, new: u32) -> bool {
        let (p, q) = (&self.old.picture, &self.new.picture);
        let paint = |a: PaintId, b: PaintId| p.paints()[a.0 as usize] == q.paints()[b.0 as usize];
        let rrect = |a: RRectId, b: RRectId| p.rrects()[a.0 as usize] == q.rrects()[b.0 as usize];
        let path =
            |a: PathId, b: PathId| is_same_path(&p.paths()[a.0 as usize], &q.paths()[b.0 as usize]);
        let stroke = |a: Option<StrokeId>, b: Option<StrokeId>| match (a, b) {
            (Some(a), Some(b)) => p.strokes()[a.0 as usize] == q.strokes()[b.0 as usize],
            (a, b) => a.is_none() && b.is_none(),
        };
        match (p.ops()[old as usize], q.ops()[new as usize]) {
            (Op::ClipRect(a), Op::ClipRect(b)) => a == b,
            (Op::ClipRRect(a), Op::ClipRRect(b)) => rrect(a, b),
            (Op::ClipPath(a), Op::ClipPath(b)) => path(a, b),
            (
                Op::SaveLayer {
                    bounds: a,
                    paint: x,
                },
                Op::SaveLayer {
                    bounds: b,
                    paint: y,
                },
            ) => a == b && p.layers()[x.0 as usize] == q.layers()[y.0 as usize],
            (
                Op::SaveLayer3d {
                    bounds: a,
                    matrix: m,
                    paint: x,
                },
                Op::SaveLayer3d {
                    bounds: b,
                    matrix: n,
                    paint: y,
                },
            ) => {
                a == b
                    && p.matrices()[m.0 as usize] == q.matrices()[n.0 as usize]
                    && p.layers()[x.0 as usize] == q.layers()[y.0 as usize]
            }
            (Op::DrawRect { rect: a, paint: x }, Op::DrawRect { rect: b, paint: y }) => {
                a == b && paint(x, y)
            }
            (Op::DrawRRect { rrect: a, paint: x }, Op::DrawRRect { rrect: b, paint: y }) => {
                rrect(a, b) && paint(x, y)
            }
            (
                Op::DrawDRRect {
                    outer: a,
                    inner: c,
                    paint: x,
                },
                Op::DrawDRRect {
                    outer: b,
                    inner: d,
                    paint: y,
                },
            ) => rrect(a, b) && rrect(c, d) && paint(x, y),
            (
                Op::DrawPath {
                    path: a,
                    stroke: c,
                    paint: x,
                },
                Op::DrawPath {
                    path: b,
                    stroke: d,
                    paint: y,
                },
            ) => stroke(c, d) && paint(x, y) && path(a, b),
            (
                Op::DrawGlyphs {
                    run: a,
                    origin: c,
                    stroke: e,
                    paint: x,
                },
                Op::DrawGlyphs {
                    run: b,
                    origin: d,
                    stroke: f,
                    paint: y,
                },
            ) => {
                let (a, b) = (&p.glyph_runs()[a.0 as usize], &q.glyph_runs()[b.0 as usize]);
                c == d && stroke(e, f) && paint(x, y) && is_same_run(a, b)
            }
            (
                Op::DrawBoxShadow {
                    caster: a,
                    shape: c,
                    sigma: e,
                    is_inset: g,
                    paint: x,
                },
                Op::DrawBoxShadow {
                    caster: b,
                    shape: d,
                    sigma: f,
                    is_inset: h,
                    paint: y,
                },
            ) => rrect(a, b) && rrect(c, d) && e == f && g == h && paint(x, y),
            (
                Op::FilterBackdrop {
                    shape: a,
                    filters: x,
                },
                Op::FilterBackdrop {
                    shape: b,
                    filters: y,
                },
            ) => rrect(a, b) && p.filters()[x.0 as usize] == q.filters()[y.0 as usize],
            // Of a different kind, or one that nobody taught this function yet.
            _ => false,
        }
    }
}

/// Paths are only equal if they are clones, but recording again often makes new ones.
fn is_same_path(a: &Path, b: &Path) -> bool {
    a == b
        || (a.bounds() == b.bounds()
            && a.fill_rule() == b.fill_rule()
            && a.elements() == b.elements())
}

fn is_same_run(a: &GlyphRun, b: &GlyphRun) -> bool {
    a.font == b.font
        && a.size == b.size
        && (Arc::ptr_eq(&a.glyphs, &b.glyphs) || a.glyphs == b.glyphs)
}

#[cfg(test)]
mod tests {
    use pwart_core::{Canvas, Color, Filter, LayerPaint, Paint, Point, RRect};
    use pwart_testing::page::Page;

    use super::*;

    const AREA: Rect = Rect::from_ltrb(0.0, 0.0, 400.0, 400.0);
    const RED: Paint = Paint::fill(Color::new(1.0, 0.0, 0.0, 1.0));

    fn record(f: impl FnOnce(&mut Canvas)) -> Picture {
        let mut canvas = Canvas::new(AREA);
        f(&mut canvas);
        canvas.finish()
    }

    fn damage(old: &Picture, new: &Picture, regions: &[Rect]) -> Vec<Rect> {
        let mut runs = RunBounds::default();
        let (old, new) = (Items::new(old, &mut runs), Items::new(new, &mut runs));
        old.damage(&new, regions)
    }

    fn square(x: f32, y: f32) -> Rect {
        Rect::from_xywh(x, y, 20.0, 20.0)
    }

    fn squares(positions: &[(f32, f32)]) -> Picture {
        record(|c| {
            positions
                .iter()
                .for_each(|(x, y)| c.draw_rect(square(*x, *y), &RED))
        })
    }

    #[test]
    fn recording_the_same_again_changes_nothing() {
        let page = Page {
            cards: 9,
            scale: 1.0,
            cursor: true,
        };
        assert_eq!(
            damage(&page.picture(), &page.picture(), &[AREA]),
            [Rect::default()]
        );
    }

    #[test]
    fn a_blinking_cursor_only_damages_itself() {
        let page = |cursor| Page {
            cards: 9,
            scale: 1.0,
            cursor,
        };
        let cursor = page(true).cursor_rect();
        for (from, to) in [(false, true), (true, false)] {
            let damage = damage(&page(from).picture(), &page(to).picture(), &[AREA]);
            assert_eq!(damage[0].union(cursor), damage[0]);
            assert!(
                damage[0].width() <= 8.0 && damage[0].height() <= 28.0,
                "{damage:?}"
            );
        }
    }

    #[test]
    fn changes_far_apart_stay_apart() {
        let old = squares(&[(10.0, 10.0), (100.0, 100.0), (300.0, 300.0)]);
        let new = squares(&[(12.0, 10.0), (100.0, 100.0), (300.0, 305.0)]);
        let [first, second, both] = [(0.0, 200.0), (200.0, 400.0), (0.0, 400.0)]
            .map(|(from, to)| Rect::from_ltrb(from, from, to, to));
        let damage = damage(&old, &new, &[first, second, both]);
        // The square in the middle did not change, but is between those that did.
        assert!(
            damage[0].right < 40.0 && damage[1].left > 290.0,
            "{damage:?}"
        );
        assert!(damage[2].width() > 280.0);
    }

    #[test]
    fn order_matters_only_where_things_overlap() {
        let (a, b) = ((10.0, 10.0), (100.0, 100.0));
        let regions = [(0.0, 60.0), (60.0, 200.0), (0.0, 200.0)]
            .map(|(from, to)| Rect::from_ltrb(from, from, to, to));
        let damage = damage(&squares(&[a, b]), &squares(&[b, a]), &regions);
        assert!(damage[0].is_empty() && damage[1].is_empty());
        assert!(!damage[2].is_empty());
    }

    #[test]
    fn everything_around_a_command_counts() {
        let picture = |change: usize| {
            record(|c| {
                let by = if change == 1 { 1.0 } else { 0.0 };
                c.concat(Affine::translate(by, 0.0));
                let clip = square(5.0, 5.0).outset(by * 0.0 + 10.0, 10.0);
                let radius = if change == 2 { 3.0 } else { 2.0 };
                c.clip_rrect(&RRect::uniform(clip, radius));
                let alpha = if change == 3 { 0.5 } else { 0.6 };
                let layer = LayerPaint::new().with_alpha(alpha);
                c.with_layer(None, &layer, |c| {
                    c.draw_rect(square(0.0, 0.0), &RED);
                    if change == 4 {
                        c.restore();
                        c.save_layer(None, &layer);
                    }
                    c.draw_rect(square(5.0, 5.0), &RED);
                });
            })
        };
        assert!(damage(&picture(0), &picture(0), &[AREA])[0].is_empty());
        for change in 1..=4 {
            let damage = damage(&picture(0), &picture(change), &[AREA]);
            assert!(!damage[0].is_empty(), "change {change} was missed");
        }
    }

    #[test]
    fn a_clip_is_different_from_none() {
        let picture = |has_clip: bool, has_layer: bool| {
            record(|c| {
                if has_clip {
                    c.clip_rect(square(0.0, 0.0).outset(30.0, 30.0));
                }
                if has_layer {
                    c.save_layer(None, &LayerPaint::new().with_alpha(0.5));
                }
                c.draw_rect(square(10.0, 10.0), &RED);
            })
        };
        let all = [(false, false), (true, false), (false, true), (true, true)];
        for old in all {
            for new in all {
                let damage = damage(&picture(old.0, old.1), &picture(new.0, new.1), &[AREA]);
                assert_eq!(damage[0].is_empty(), old == new, "{old:?} to {new:?}");
            }
        }
    }

    #[test]
    fn filters_spread_damage() {
        let picture = |x: f32| {
            record(|c| {
                let blur = LayerPaint::new().with_filter(Filter::Blur(10.0));
                c.with_layer(None, &blur, |c| c.draw_rect(square(x, 100.0), &RED));
            })
        };
        let damage = damage(&picture(100.0), &picture(101.0), &[AREA]);
        assert!(
            damage[0].left <= 70.0 && damage[0].right >= 151.0,
            "{damage:?}"
        );
    }

    #[test]
    fn backdrop_filters_read_across_regions() {
        let glass = RRect::uniform(Rect::from_ltrb(0.0, 50.0, 400.0, 150.0), 0.0);
        let picture = |x: f32| {
            record(|c| {
                c.draw_rect(square(x, 100.0), &RED);
                c.filter_backdrop(&glass, &[Filter::Blur(30.0)]);
            })
        };
        let (old, new) = (picture(300.0), picture(301.0));
        // The square is outside of both regions.
        let regions = [
            Rect::from_ltrb(0.0, 0.0, 200.0, 200.0),
            Rect::from_ltrb(0.0, 200.0, 200.0, 400.0),
        ];
        let damage = damage(&old, &new, &regions);
        assert!(damage[0].height() >= 100.0);
        assert!(damage[1].is_empty());

        let items = Items::new(&new, &mut RunBounds::default());
        let needed = items.needed_for(regions[0]);
        assert!(needed.right >= 400.0, "{needed:?}");
        assert_eq!(items.needed_for(regions[1]), regions[1]);
    }

    #[test]
    fn new_paths_with_the_same_points_are_the_same() {
        let picture = |x| {
            let path = Path::from_rrect(&RRect::uniform(square(x, 20.0), 5.0));
            record(|c| c.draw_path(&path, &RED))
        };
        assert!(damage(&picture(20.0), &picture(20.0), &[AREA])[0].is_empty());
        assert!(!damage(&picture(20.0), &picture(21.0), &[AREA])[0].is_empty());
    }

    #[test]
    fn deeply_nested_layers_are_no_problem() {
        let picture = || {
            record(|c| {
                for _ in 0..20_000 {
                    c.save_layer(None, &LayerPaint::new().with_alpha(0.9));
                }
                for i in 0..100 {
                    c.draw_rect(square(i as f32, 0.0), &RED);
                }
                c.concat(Affine::translate(Point::default().x, 1.0));
            })
        };
        assert!(damage(&picture(), &picture(), &[AREA])[0].is_empty());
    }
}
