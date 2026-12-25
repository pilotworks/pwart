//! Turns a `Picture` into instanced draws. Pure CPU code, testable without a GPU.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use pwart_core::{Affine, BlendMode, Op, Picture, Rect};

/// How many batches a command may look back through. Keeps planning linear.
const MAX_LOOKBACK: usize = 32;

/// Mirrors `struct Transform` in `shape.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuTransform {
    pub matrix: [f32; 4],
    pub translation: [f32; 2],
    pub units_per_pixel: [f32; 2],
}

/// Mirrors the vertex inputs in `shape.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct Instance {
    pub rect_local: [f32; 4],
    pub transform_id: u32,
    pub paint_id: u32,
}

/// Instances drawn with a single draw call.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Batch {
    pub blend: BlendMode,
    pub instances: Range<u32>,
    /// Union of the bounds of all its instances, in device pixels.
    bounds: Rect,
}

/// Everything needed to draw one picture. Reused between frames so that its
/// buffers only grow.
#[derive(Default)]
pub(crate) struct Plan {
    pub transforms: Vec<GpuTransform>,
    pub paints: Vec<[f32; 4]>,
    /// Grouped by batch.
    pub instances: Vec<Instance>,
    pub batches: Vec<Batch>,
    /// Instances in drawing order, with the index of their batch.
    ordered: Vec<(Instance, u32)>,
    saved: Vec<State>,
}

#[derive(Clone, Copy)]
struct State {
    transform: Affine,
    /// Set by the first command that uses `transform`.
    prepared: Option<Prepared>,
}

#[derive(Clone, Copy)]
enum Prepared {
    /// Cannot be drawn with.
    Unusable,
    Ready {
        id: u32,
        units_per_pixel: [f32; 2],
    },
}

impl Plan {
    /// With `merge` off, every command becomes its own batch.
    pub fn build(&mut self, picture: &Picture, viewport: Rect, merge: bool) {
        self.transforms.clear();
        self.paints.clear();
        self.instances.clear();
        self.batches.clear();
        self.ordered.clear();
        self.saved.clear();

        let paints = picture.paints();
        self.paints
            .extend(paints.iter().map(|p| p.premultiplied_color()));

        let mut state = State {
            transform: Affine::IDENTITY,
            prepared: None,
        };
        for op in picture.ops() {
            match *op {
                Op::Save => self.saved.push(state),
                Op::Restore => {
                    if let Some(previous) = self.saved.pop() {
                        state = previous;
                    }
                }
                Op::Concat(inner) => {
                    state = State {
                        transform: inner.then(state.transform),
                        prepared: None,
                    };
                }
                Op::DrawRect { rect, paint } => {
                    let prepared = *state
                        .prepared
                        .get_or_insert_with(|| prepare(&mut self.transforms, state.transform));
                    let Prepared::Ready {
                        id,
                        units_per_pixel: [dx, dy],
                    } = prepared
                    else {
                        continue;
                    };
                    // Must match how far the vertex shader grows the quad.
                    let bounds = state.transform.map_rect_bounds(rect.outset(dx, dy));
                    if !bounds.is_finite() || !bounds.intersects(viewport) {
                        continue;
                    }
                    let instance = Instance {
                        rect_local: [rect.left, rect.top, rect.right, rect.bottom],
                        transform_id: id,
                        paint_id: paint.0,
                    };
                    let blend = paints[paint.0 as usize].blend;
                    let batch = self.assign_batch(blend, bounds, merge);
                    self.ordered.push((instance, batch));
                }
                _ => unimplemented!("{op:?}"),
            }
        }
        self.group_instances();
    }

    /// Finds the batch for a command and counts it in.
    ///
    /// The command may only join an older batch if it touches nothing in the
    /// batches it would jump over, so the picture looks as if drawn in order.
    fn assign_batch(&mut self, blend: BlendMode, bounds: Rect, merge: bool) -> u32 {
        if merge {
            let recent = self.batches.iter_mut().enumerate().rev();
            for (index, batch) in recent.take(MAX_LOOKBACK) {
                if batch.blend == blend {
                    batch.bounds = batch.bounds.union(bounds);
                    batch.instances.end += 1;
                    return index as u32;
                }
                if batch.bounds.intersects(bounds) {
                    break;
                }
            }
        }
        self.batches.push(Batch {
            blend,
            instances: 0..1,
            bounds,
        });
        (self.batches.len() - 1) as u32
    }

    /// Counting sort: groups instances by batch, keeping drawing order inside
    /// each one. Until here `Batch::instances` only holds a count, as `0..count`.
    fn group_instances(&mut self) {
        let mut start = 0;
        for batch in &mut self.batches {
            let count = batch.instances.end;
            // `end` is the write position while filling and ends up in place.
            batch.instances = start..start;
            start += count;
        }
        self.instances
            .resize(self.ordered.len(), Instance::zeroed());
        for &(instance, batch) in &self.ordered {
            let range = &mut self.batches[batch as usize].instances;
            self.instances[range.end as usize] = instance;
            range.end += 1;
        }
    }
}

fn prepare(transforms: &mut Vec<GpuTransform>, transform: Affine) -> Prepared {
    let Some(units_per_pixel) = transform.local_units_per_pixel() else {
        return Prepared::Unusable;
    };
    let Affine { a, b, c, d, e, f } = transform;
    transforms.push(GpuTransform {
        matrix: [a, b, c, d],
        translation: [e, f],
        units_per_pixel,
    });
    Prepared::Ready {
        id: (transforms.len() - 1) as u32,
        units_per_pixel,
    }
}

#[cfg(test)]
mod tests {
    use std::mem::offset_of;

    use pwart_core::{Canvas, Color, Paint};
    use pwart_testing::{random_picture, scenes};

    use super::*;

    const VIEWPORT: Rect = Rect::from_ltrb(0.0, 0.0, 400.0, 300.0);
    const OVER: Paint = Paint::fill(Color::BLACK);
    const PLUS: Paint = OVER.with_blend(BlendMode::Plus);

    fn plan(picture: &Picture) -> Plan {
        let mut plan = Plan::default();
        plan.build(picture, VIEWPORT, true);
        plan
    }

    fn record(f: impl FnOnce(&mut Canvas)) -> Plan {
        let mut canvas = Canvas::new(VIEWPORT);
        f(&mut canvas);
        plan(&canvas.finish())
    }

    fn square(x: f32) -> Rect {
        Rect::from_xywh(x, 10.0, 20.0, 20.0)
    }

    fn batch_sizes(plan: &Plan) -> Vec<usize> {
        plan.batches.iter().map(|b| b.instances.len()).collect()
    }

    #[test]
    fn layouts_match_wgsl() {
        assert_eq!(offset_of!(GpuTransform, translation), 16);
        assert_eq!(offset_of!(GpuTransform, units_per_pixel), 24);
        assert_eq!(size_of::<GpuTransform>(), 32);
        assert_eq!(offset_of!(Instance, transform_id), 16);
        assert_eq!(offset_of!(Instance, paint_id), 20);
        assert_eq!(size_of::<Instance>(), 24);
    }

    #[test]
    fn ten_thousand_rects_fit_in_one_batch() {
        let scene = scenes::find("grid_10000").unwrap();
        let plan = plan(&scene.picture(Affine::IDENTITY));
        assert_eq!(batch_sizes(&plan), [10_000]);
        assert_eq!(plan.transforms.len(), 1);
    }

    #[test]
    fn jumps_over_batches_it_does_not_touch() {
        let plan = record(|c| {
            c.draw_rect(square(0.0), &OVER);
            c.draw_rect(square(100.0), &PLUS);
            c.draw_rect(square(200.0), &OVER);
        });
        assert_eq!(batch_sizes(&plan), [2, 1]);
    }

    #[test]
    fn does_not_jump_over_an_overlapping_batch() {
        let plan = record(|c| {
            c.draw_rect(square(0.0), &OVER);
            c.draw_rect(square(100.0), &PLUS);
            c.draw_rect(square(110.0), &OVER);
        });
        assert_eq!(batch_sizes(&plan), [1, 1, 1]);
    }

    #[test]
    fn antialiased_edges_count_as_overlap() {
        // The rects are half a pixel apart, but both touch the pixel between.
        let plan = record(|c| {
            c.draw_rect(square(0.0), &OVER);
            c.draw_rect(square(100.25), &PLUS);
            c.draw_rect(square(120.75), &OVER);
        });
        assert_eq!(batch_sizes(&plan), [1, 1, 1]);
    }

    #[test]
    fn grouping_keeps_drawing_order_inside_a_batch() {
        let plan = record(|c| {
            for i in 0..6 {
                let paint = if i % 2 == 0 { &OVER } else { &PLUS };
                c.draw_rect(square(50.0 * i as f32), paint);
            }
        });
        let lefts: Vec<f32> = plan.instances.iter().map(|i| i.rect_local[0]).collect();
        assert_eq!(lefts, [0.0, 100.0, 200.0, 50.0, 150.0, 250.0]);
        assert_eq!(plan.batches[0].instances, 0..3);
        assert_eq!(plan.batches[1].instances, 3..6);
    }

    #[test]
    fn invisible_commands_are_dropped() {
        let plan = record(|c| {
            c.draw_rect(Rect::from_xywh(-50.0, 0.0, 20.0, 20.0), &OVER);
            c.draw_rect(Rect::from_xywh(0.0, 400.0, 20.0, 20.0), &OVER);
            c.concat(Affine::scale(0.0, 1.0));
            c.draw_rect(square(0.0), &OVER);
        });
        assert!(plan.instances.is_empty());
        assert!(plan.batches.is_empty());
    }

    #[test]
    fn transforms_are_shared_and_restored() {
        let plan = record(|c| {
            c.draw_rect(square(0.0), &OVER);
            c.with_save(|c| {
                c.concat(Affine::translate(0.0, 50.0));
                c.draw_rect(square(0.0), &OVER);
                c.draw_rect(square(50.0), &OVER);
            });
            c.draw_rect(square(50.0), &OVER);
        });
        let ids: Vec<u32> = plan.instances.iter().map(|i| i.transform_id).collect();
        assert_eq!(ids, [0, 1, 1, 0]);
    }

    /// Every overlapping pair must be drawn in its original order.
    #[test]
    fn batching_never_swaps_overlapping_commands() {
        let mut merged_any = false;
        for seed in 0..200 {
            let picture = random_picture(seed, 400.0, 300.0, 60);
            let merged = plan(&picture);
            merged_any |= merged.batches.len() < merged.ordered.len();

            let bounds = |i: &Instance| {
                let t = merged.transforms[i.transform_id as usize];
                let [a, b, c, d] = t.matrix;
                let [e, f] = t.translation;
                let [left, top, right, bottom] = i.rect_local;
                let [dx, dy] = t.units_per_pixel;
                Affine::new(a, b, c, d, e, f)
                    .map_rect_bounds(Rect::from_ltrb(left, top, right, bottom).outset(dx, dy))
            };
            let ordered = &merged.ordered;
            for (i, (first, first_batch)) in ordered.iter().enumerate() {
                for (second, second_batch) in &ordered[i + 1..] {
                    assert!(
                        first_batch <= second_batch || !bounds(first).intersects(bounds(second)),
                        "seed {seed}: {first:?} is drawn after {second:?}"
                    );
                }
            }
        }
        assert!(merged_any);
    }
}
