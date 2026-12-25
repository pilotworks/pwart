//! Splits filters into render passes. Pure CPU code, testable without a GPU.
//!
//! A Gaussian blur is separable: one pass along x and one along y give the same
//! result as the two-dimensional kernel. Large blurs would still have to read
//! hundreds of pixels each, so they work on a smaller copy. Whatever detail that
//! loses would not have survived the blur anyway.

use bytemuck::{Pod, Zeroable};
use pwart_core::Rect;
use pwart_raster::{DeviceFilter, PixelRect, blur_block, kernel_radius};

/// How many pixels along each axis are averaged at once.
const MAX_STEP: i32 = 8;

/// One entry point of `filter.wgsl` each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilterKind {
    Downsample,
    Halve,
    Blur,
    Upsample,
    Shadow,
    ColorMatrix,
}

impl FilterKind {
    pub const ALL: [Self; 6] = [
        Self::Downsample,
        Self::Halve,
        Self::Blur,
        Self::Upsample,
        Self::Shadow,
        Self::ColorMatrix,
    ];
}

/// Mirrors `filter.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuFilter {
    pub source_offset: [i32; 2],
    pub source_size: [i32; 2],
    pub second_size: [i32; 2],
    pub step: [i32; 2],
    pub shift: [f32; 2],
    pub sigma: f32,
    pub is_mirrored: u32,
    /// Rows for red, green, blue and alpha.
    pub matrix: [[f32; 4]; 4],
    /// What the matrix adds, or the color of a shadow.
    pub color: [f32; 4],
}

/// What a pass reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilterSource {
    /// What the whole chain of filters is applied to.
    Input,
    /// Result of an earlier pass, as an index into `Plan::filter_passes`.
    Pass(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FilterPass {
    pub kind: FilterKind,
    pub source: FilterSource,
    /// The blurred copy, for shadows.
    pub second: Option<FilterSource>,
    /// Size of the result in pixels.
    pub size: (u32, u32),
    pub params: GpuFilter,
}

/// What is outside of the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    Transparent,
    /// The input again, as in a mirror. The result covers the same pixels.
    Mirror,
}

/// A finished image, and the device pixels it covers.
#[derive(Clone, Copy, Debug)]
struct Layer {
    source: FilterSource,
    region: PixelRect,
}

/// Appends the passes that turn `input` into the filtered image. Returns the
/// device pixels it covers, which may be fewer than the `wanted` ones: the rest is
/// transparent.
///
/// `max` is the largest texture size.
pub(crate) fn plan_filters(
    passes: &mut Vec<FilterPass>,
    filters: &[DeviceFilter],
    input: PixelRect,
    wanted: PixelRect,
    edge: Edge,
    max: i32,
) -> PixelRect {
    // What each filter has to produce for the ones after it.
    let mut needed = vec![wanted];
    for filter in filters.iter().skip(1).rev() {
        needed.push(filter.reads(needed[needed.len() - 1]));
    }
    let mut chain = Chain {
        passes,
        edge,
        wanted,
        max,
    };
    let mut layer = Layer {
        source: FilterSource::Input,
        region: input,
    };
    for (filter, needed) in filters.iter().zip(needed.into_iter().rev()) {
        let region = match edge {
            Edge::Mirror => input,
            Edge::Transparent => {
                let available = filter.reaches(layer.region);
                chain.usable(available.intersection(needed))
            }
        };
        layer = chain.filter(layer, filter, region);
    }
    layer.region
}

/// Cuts off what does not fit into a texture, as far away from `important` as
/// possible.
pub(crate) fn trimmed(region: PixelRect, important: PixelRect, max: i32) -> PixelRect {
    let trim = |from: i32, to: i32, low: i32, high: i32| {
        // Areas can span all of `i32` before they are cut.
        let [from, to, low, high, max] = [from, to, low, high, max].map(i64::from);
        if to - from <= max {
            return (from as i32, to as i32);
        }
        let start = (low + (high - low) / 2 - max / 2).clamp(from, to - max);
        (start as i32, (start + max) as i32)
    };
    let (left, right) = trim(region.left, region.right, important.left, important.right);
    let (top, bottom) = trim(region.top, region.bottom, important.top, important.bottom);
    PixelRect::new(left, top, right, bottom)
}

/// Textures cannot be empty. The extra pixel turns out transparent.
fn at_least_one_pixel(r: PixelRect) -> PixelRect {
    PixelRect::new(
        r.left,
        r.top,
        r.right.max(r.left + 1),
        r.bottom.max(r.top + 1),
    )
}

pub(crate) fn pixel_rect(rect: Rect) -> PixelRect {
    PixelRect::round_out(
        f64::from(rect.left),
        f64::from(rect.top),
        f64::from(rect.right),
        f64::from(rect.bottom),
    )
}

pub(crate) fn device_rect(r: PixelRect) -> Rect {
    let [left, top, right, bottom] = [r.left, r.top, r.right, r.bottom].map(|v| v as f32);
    Rect::from_ltrb(left, top, right, bottom)
}

fn size(r: PixelRect) -> [i32; 2] {
    [r.width() as i32, r.height() as i32]
}

struct Chain<'a> {
    passes: &'a mut Vec<FilterPass>,
    edge: Edge,
    wanted: PixelRect,
    /// Largest texture size.
    max: i32,
}

impl Chain<'_> {
    /// Something that a texture can have as its size.
    fn usable(&self, region: PixelRect) -> PixelRect {
        at_least_one_pixel(trimmed(region, self.wanted, self.max))
    }

    fn filter(&mut self, input: Layer, filter: &DeviceFilter, region: PixelRect) -> Layer {
        match filter {
            DeviceFilter::Blur(sigma) => self.blur(input, *sigma, region),
            DeviceFilter::Shadow {
                sigma,
                offset,
                color,
            } => {
                let blurred = if *sigma == [0.0; 2] {
                    input
                } else {
                    let everything = match self.edge {
                        Edge::Mirror => region,
                        Edge::Transparent => {
                            let part = filter.reads(region);
                            let all = DeviceFilter::Blur(*sigma).reaches(input.region);
                            self.usable(all.intersection(part))
                        }
                    };
                    self.blur(input, *sigma, everything)
                };
                // Whole pixels and the rest are kept apart. A sum would be rounded, and
                // differently for every region.
                let whole = offset.map(|v| (-v).floor());
                let params = GpuFilter {
                    second_size: size(blurred.region),
                    step: [
                        region.left - blurred.region.left + whole[0] as i32,
                        region.top - blurred.region.top + whole[1] as i32,
                    ],
                    shift: [-offset[0] - whole[0], -offset[1] - whole[1]],
                    color: *color,
                    ..self.reading(input, region)
                };
                self.push(FilterKind::Shadow, input, Some(blurred), region, params)
            }
            DeviceFilter::ColorMatrix(m, range) => {
                let row = |i: usize| [m[i * 5], m[i * 5 + 1], m[i * 5 + 2], m[i * 5 + 3]];
                let params = GpuFilter {
                    matrix: [row(0), row(1), row(2), row(3)],
                    color: [m[4], m[9], m[14], m[19]],
                    // This filter has no use for these fields otherwise.
                    shift: [range.min(), range.max()],
                    ..self.reading(input, region)
                };
                self.push(FilterKind::ColorMatrix, input, None, region, params)
            }
        }
    }

    fn blur(&mut self, input: Layer, sigma: [f32; 2], region: PixelRect) -> Layer {
        let factors = sigma.map(blur_block);
        if factors == [1, 1] {
            return self.blur_at_this_size(input, sigma, region);
        }
        let small_sigma = [0, 1].map(|i| sigma_after_shrinking(sigma[i], factors[i]));

        // Each small pixel is the average of a block. A mirror has to be applied
        // here already, since its edge may lie inside of a block.
        let margin = match self.edge {
            // Halving reaches one pixel farther than the input.
            Edge::Transparent => [1; 2],
            Edge::Mirror => small_sigma.map(|s| kernel_radius(f64::from(s)) as i32 + 3),
        };
        // An axis that is not shrunk by the first pass may have no room for that. Then the
        // outermost pixels miss a part of the mirror image.
        let halvings = factors.map(|f| f.min(2));
        let first_step = if factors == halvings {
            halvings
        } else {
            [0, 1].map(|i| (factors[i] / halvings[i]).min(MAX_STEP))
        };
        let input_size = size(input.region);
        let margin = [0, 1].map(|i| {
            let left = factors[i] / first_step[i];
            let blocks = input_size[i] / factors[i] + 2;
            margin[i].min(((self.max / left - blocks) / 2).max(0))
        });

        // Blocks begin at multiples of their size, wherever the input begins. The
        // result then does not depend on which part of a layer is being drawn.
        let block = |v: i32, axis: usize| v.div_euclid(factors[axis]);
        let base = [
            (block(input.region.left, 0) - margin[0]) * factors[0],
            (block(input.region.top, 1) - margin[1]) * factors[1],
        ];
        let count = |end: i32, axis: usize| {
            block(end + factors[axis] - 1 - base[axis], axis) + margin[axis]
        };
        let small = PixelRect::new(
            0,
            0,
            count(input.region.right, 0),
            count(input.region.bottom, 1),
        );
        let mut params = GpuFilter {
            source_offset: [base[0] - input.region.left, base[1] - input.region.top],
            ..self.reading(input, input.region)
        };
        // An average of averages is still an average. A single large step would leave
        // the GPU with few pixels that take very long each.
        //
        // The last halving is done with a smoother filter. How much an average blurs
        // depends on where a pixel is in its block. That does not show if the blocks are
        // small compared to the blur.
        let mut left = factors;
        let mut shrunk = input;
        while left != [1, 1] {
            let kind = if left == halvings {
                params.step = halvings;
                FilterKind::Halve
            } else {
                params.step = [0, 1].map(|i| (left[i] / halvings[i]).min(MAX_STEP));
                FilterKind::Downsample
            };
            left = [0, 1].map(|i| left[i] / params.step[i]);
            // Without margins, a block may still stick out a little.
            let end = |count: i32, axis: usize| (count * left[axis]).min(self.max);
            let region = PixelRect::new(0, 0, end(small.right, 0), end(small.bottom, 1));
            shrunk = self.push(kind, shrunk, None, region, params);
            params = GpuFilter {
                source_size: size(region),
                ..GpuFilter::zeroed()
            };
        }

        // From here on, everything is counted in small pixels. One more on each side
        // for interpolation.
        let first = |v: i32, axis: usize| (v - base[axis]).div_euclid(factors[axis]) - 1;
        let last = |v: i32, axis: usize| (v - 1 - base[axis]).div_euclid(factors[axis]) + 2;
        let part = PixelRect::new(
            first(region.left, 0),
            first(region.top, 1),
            last(region.right, 0),
            last(region.bottom, 1),
        );
        let part = trimmed(part, part, self.max);
        let edge = std::mem::replace(&mut self.edge, Edge::Transparent);
        let blurred = self.blur_at_this_size(shrunk, small_sigma, part);
        self.edge = edge;

        let shift = |start: i32, axis: usize, part: i32| {
            (start - base[axis]) as f32 / factors[axis] as f32 - part as f32
        };
        let params = GpuFilter {
            step: factors,
            shift: [
                shift(region.left, 0, part.left),
                shift(region.top, 1, part.top),
            ],
            source_size: size(part),
            ..GpuFilter::zeroed()
        };
        self.push(FilterKind::Upsample, blurred, None, region, params)
    }

    fn blur_at_this_size(&mut self, input: Layer, sigma: [f32; 2], region: PixelRect) -> Layer {
        // The second pass needs rows that are not part of the result.
        let radius = kernel_radius(f64::from(sigma[1])) as i32;
        let rows = PixelRect::new(
            region.left,
            (region.top - radius).max(input.region.top),
            region.right,
            (region.bottom + radius).min(input.region.bottom),
        );
        let rows = at_least_one_pixel(rows);
        let mut layer = input;
        for (region, step, sigma) in [(rows, [1, 0], sigma[0]), (region, [0, 1], sigma[1])] {
            let params = GpuFilter {
                step,
                sigma,
                ..self.reading(layer, region)
            };
            layer = self.push(FilterKind::Blur, layer, None, region, params);
        }
        layer
    }

    /// Parameters for reading the pixel at the same place.
    fn reading(&self, source: Layer, region: PixelRect) -> GpuFilter {
        GpuFilter {
            source_offset: [
                region.left - source.region.left,
                region.top - source.region.top,
            ],
            source_size: size(source.region),
            is_mirrored: u32::from(self.edge == Edge::Mirror),
            ..GpuFilter::zeroed()
        }
    }

    fn push(
        &mut self,
        kind: FilterKind,
        input: Layer,
        second: Option<Layer>,
        region: PixelRect,
        params: GpuFilter,
    ) -> Layer {
        self.passes.push(FilterPass {
            kind,
            source: input.source,
            second: second.map(|layer| layer.source),
            size: (region.width(), region.height()),
            params,
        });
        Layer {
            source: FilterSource::Pass(self.passes.len() - 1),
            region,
        }
    }
}

/// Shrinking and enlarging blur the image as well. Variances add up, so what they
/// contribute can be left out of the real blur.
fn sigma_after_shrinking(sigma: f32, factor: i32) -> f32 {
    if factor == 1 {
        return sigma;
    }
    let squared = (factor * factor) as f32;
    // Of `factor / 2` pixels next to each other.
    let averaging = (squared / 4.0 - 1.0) / 12.0;
    // The weights 1, 3, 3, 1 for what is left after that.
    let halving = 0.75 * squared / 4.0;
    // The B-spline used for enlarging.
    let interpolation = squared / 4.0;
    ((sigma * sigma - averaging - halving - interpolation) / squared).sqrt()
}

#[cfg(test)]
mod tests {
    use std::mem::offset_of;

    use super::*;

    const INPUT: PixelRect = PixelRect::new(100, 100, 200, 150);
    const SCREEN: PixelRect = PixelRect::new(0, 0, 400, 300);

    fn plan(filters: &[DeviceFilter], edge: Edge) -> (Vec<FilterPass>, PixelRect) {
        let mut passes = Vec::new();
        let region = plan_filters(&mut passes, filters, INPUT, SCREEN, edge, 8192);
        (passes, region)
    }

    fn kinds(passes: &[FilterPass]) -> Vec<FilterKind> {
        passes.iter().map(|p| p.kind).collect()
    }

    #[test]
    fn layout_matches_wgsl() {
        assert_eq!(offset_of!(GpuFilter, shift), 32);
        assert_eq!(offset_of!(GpuFilter, sigma), 40);
        assert_eq!(offset_of!(GpuFilter, matrix), 48);
        assert_eq!(offset_of!(GpuFilter, color), 112);
        assert_eq!(size_of::<GpuFilter>(), 128);
    }

    #[test]
    fn only_large_blurs_work_on_a_smaller_copy() {
        use FilterKind::{Blur, Downsample, Halve, Upsample};
        let (passes, region) = plan(&[DeviceFilter::Blur([3.0; 2])], Edge::Transparent);
        assert_eq!(kinds(&passes), [Blur, Blur]);
        assert_eq!(region, PixelRect::new(91, 91, 209, 159));

        let (passes, _) = plan(&[DeviceFilter::Blur([30.0; 2])], Edge::Transparent);
        assert_eq!(kinds(&passes), [Downsample, Halve, Blur, Blur, Upsample]);
        // Blocks of 16 pixels, from 96 to 208 and from 96 to 160, and one more on every
        // side. First, they are only shrunk to twice that size.
        assert_eq!(passes[0].size, (18, 12));
        assert_eq!(passes[1].size, (9, 6));
    }

    /// The parts have to add up to the blur that was asked for.
    #[test]
    fn shrinking_keeps_the_variance() {
        for sigma in [4.1, 8.5, 16.0, 100.0, 256.0] {
            let factor = blur_block(sigma);
            let small = sigma_after_shrinking(sigma, factor);
            assert!((1.5..=3.5).contains(&small), "{sigma} became {small}");
            let n = factor as f32;
            let shrinking = (n * n / 4.0 - 1.0) / 12.0 + 0.75 * n * n / 4.0;
            let variance = small * small * n * n + shrinking + n * n / 4.0;
            assert!((variance.sqrt() - sigma).abs() < 1e-2);
        }
    }

    #[test]
    fn filters_leave_out_what_nobody_will_see() {
        let mut passes = Vec::new();
        let blur = DeviceFilter::Blur([2.0; 2]);
        let wanted = PixelRect::new(150, 120, 160, 130);
        let filters = [blur.clone(), blur];
        let region = plan_filters(
            &mut passes,
            &filters,
            INPUT,
            wanted,
            Edge::Transparent,
            8192,
        );
        assert_eq!(region, wanted);
        // The second blur reads six pixels on each side.
        assert_eq!(passes[1].size, (22, 22));
        assert_eq!(passes[3].size, (10, 10));
    }

    #[test]
    fn mirrored_filters_keep_the_region() {
        let filters = [
            DeviceFilter::Blur([20.0; 2]),
            DeviceFilter::Shadow {
                sigma: [3.0; 2],
                offset: [5.0, 5.0],
                color: [1.0; 4],
            },
        ];
        let (passes, region) = plan(&filters, Edge::Mirror);
        assert_eq!(region, INPUT);
        assert_eq!(passes.last().unwrap().size, (100, 50));
    }

    #[test]
    fn nothing_exceeds_the_largest_texture() {
        let mut passes = Vec::new();
        let filters = [
            DeviceFilter::Blur([5.0; 2]),
            DeviceFilter::Shadow {
                sigma: [100.0; 2],
                offset: [-90.0, 70.0],
                color: [1.0; 4],
            },
            DeviceFilter::Blur([5.0; 2]),
        ];
        let input = PixelRect::new(-60, -60, 196, 196);
        let screen = PixelRect::new(0, 0, 250, 250);
        plan_filters(&mut passes, &filters, input, screen, Edge::Transparent, 256);
        for pass in &passes {
            assert!(pass.size.0 <= 256 && pass.size.1 <= 256, "{pass:?}");
        }
    }

    /// Found by the fuzzer: a blur with very different sizes along x and y.
    #[test]
    fn inputs_as_large_as_a_texture_leave_room_for_no_margin() {
        const MAX: i32 = 1024;
        for edge in [Edge::Mirror, Edge::Transparent] {
            for size in [MAX - 60, MAX - 5, MAX] {
                for sigma in [[8.0, 3.0], [20.0, 5.0], [5.0, 60.0], [0.0, 200.0], [5.0; 2]] {
                    let mut passes = Vec::new();
                    let input = PixelRect::new(-7, 3, size - 7, size + 3);
                    let filters = [DeviceFilter::Blur(sigma)];
                    plan_filters(&mut passes, &filters, input, input, edge, MAX);
                    for pass in &passes {
                        let (width, height) = pass.size;
                        assert!(width.max(height) <= MAX as u32, "{sigma:?} {pass:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn enormous_areas_can_be_trimmed() {
        let all = PixelRect::new(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        let kept = trimmed(all, PixelRect::new(0, 0, 100, 100), 1000);
        assert_eq!(kept, PixelRect::new(-450, -450, 550, 550));
    }

    #[test]
    fn trimming_keeps_the_important_part() {
        let region = PixelRect::new(-500, 0, 1500, 10);
        let kept = trimmed(region, PixelRect::new(0, 0, 1000, 10), 1200);
        assert_eq!(kept, PixelRect::new(-100, 0, 1100, 10));
    }
}
