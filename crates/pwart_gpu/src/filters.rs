//! Splits filters into render passes. Pure CPU code, testable without a GPU.
//!
//! A Gaussian blur is separable: one pass along x and one along y give the same
//! result as the two-dimensional kernel. Large blurs would still have to read
//! hundreds of pixels each, so they work on a smaller copy. Whatever detail that
//! loses would not have survived the blur anyway.

use bytemuck::{Pod, Zeroable};
use pwart_core::Rect;
use pwart_raster::{DeviceFilter, PixelRect, kernel_radius};

/// Blurs up to this standard deviation are done at full size.
const MAX_DIRECT_SIGMA: f32 = 8.0;

/// One entry point of `filter.wgsl` each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilterKind {
    Downsample,
    Blur,
    Upsample,
    Shadow,
    ColorMatrix,
}

impl FilterKind {
    pub const ALL: [Self; 5] = [
        Self::Downsample,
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
        if to - from <= max {
            return (from, to);
        }
        let start = (low + (high - low) / 2 - max / 2).clamp(from, to - max);
        (start, start + max)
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
                let params = GpuFilter {
                    second_size: size(blurred.region),
                    shift: [
                        (region.left - blurred.region.left) as f32 - offset[0],
                        (region.top - blurred.region.top) as f32 - offset[1],
                    ],
                    color: *color,
                    ..self.reading(input, region)
                };
                self.push(FilterKind::Shadow, input, Some(blurred), region, params)
            }
            DeviceFilter::ColorMatrix(m) => {
                let row = |i: usize| [m[i * 5], m[i * 5 + 1], m[i * 5 + 2], m[i * 5 + 3]];
                let params = GpuFilter {
                    matrix: [row(0), row(1), row(2), row(3)],
                    color: [m[4], m[9], m[14], m[19]],
                    ..self.reading(input, region)
                };
                self.push(FilterKind::ColorMatrix, input, None, region, params)
            }
        }
    }

    fn blur(&mut self, input: Layer, sigma: [f32; 2], region: PixelRect) -> Layer {
        let factors = sigma.map(shrink_factor);
        if factors == [1, 1] {
            return self.blur_at_this_size(input, sigma, region);
        }
        let small_sigma = [0, 1].map(|i| sigma_after_shrinking(sigma[i], factors[i]));

        // Each small pixel is the average of a block. A mirror has to be applied
        // here already, since its edge may lie inside of a block.
        let margin = match self.edge {
            Edge::Transparent => [0; 2],
            Edge::Mirror => small_sigma.map(|s| kernel_radius(f64::from(s)) as i32 + 1),
        };
        let [width, height] = size(input.region);
        let base = [
            input.region.left - margin[0] * factors[0],
            input.region.top - margin[1] * factors[1],
        ];
        let small = PixelRect::new(
            0,
            0,
            (width + factors[0] - 1) / factors[0] + 2 * margin[0],
            (height + factors[1] - 1) / factors[1] + 2 * margin[1],
        );
        let params = GpuFilter {
            source_offset: [base[0] - input.region.left, base[1] - input.region.top],
            step: factors,
            ..self.reading(input, input.region)
        };
        let shrunk = self.push(FilterKind::Downsample, input, None, small, params);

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

/// How many pixels become one. A power of two, which leaves a standard deviation
/// between about 4 and 8 for the small image.
fn shrink_factor(sigma: f32) -> i32 {
    let mut factor = 1;
    while sigma / factor as f32 > MAX_DIRECT_SIGMA {
        factor *= 2;
    }
    factor
}

/// Shrinking and enlarging blur the image as well. Variances add up, so what they
/// contribute can be left out of the real blur.
fn sigma_after_shrinking(sigma: f32, factor: i32) -> f32 {
    if factor == 1 {
        return sigma;
    }
    let squared = (factor * factor) as f32;
    // Of `factor` pixels next to each other.
    let averaging = (squared - 1.0) / 12.0;
    // Linear interpolation, averaged over all positions between two pixels.
    let interpolation = squared / 6.0;
    ((sigma * sigma - averaging - interpolation) / squared).sqrt()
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
        use FilterKind::{Blur, Downsample, Upsample};
        let (passes, region) = plan(&[DeviceFilter::Blur([8.0; 2])], Edge::Transparent);
        assert_eq!(kinds(&passes), [Blur, Blur]);
        assert_eq!(region, PixelRect::new(76, 76, 224, 174));

        let (passes, _) = plan(&[DeviceFilter::Blur([30.0; 2])], Edge::Transparent);
        assert_eq!(kinds(&passes), [Downsample, Blur, Blur, Upsample]);
        assert_eq!(passes[0].size, (25, 13));
    }

    /// The parts have to add up to the blur that was asked for.
    #[test]
    fn shrinking_keeps_the_variance() {
        for sigma in [8.5, 16.0, 100.0, 256.0] {
            let factor = shrink_factor(sigma);
            let small = sigma_after_shrinking(sigma, factor);
            assert!((3.5..=8.0).contains(&small), "{sigma} became {small}");
            let n = factor as f32;
            let variance = small * small * n * n + (n * n - 1.0) / 12.0 + n * n / 6.0;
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

    #[test]
    fn trimming_keeps_the_important_part() {
        let region = PixelRect::new(-500, 0, 1500, 10);
        let kept = trimmed(region, PixelRect::new(0, 0, 1000, 10), 1200);
        assert_eq!(kept, PixelRect::new(-100, 0, 1100, 10));
    }
}
