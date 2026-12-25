//! Filters in device space, and their exact versions for the CPU renderer. The
//! GPU renderer shares the first part, but takes shortcuts for large blurs.

use pwart_core::{Affine, ColorRange, Filter, Rect};

use crate::{mask::PixelRect, shade::mix};

/// Larger blurs are limited to this, in device pixels. They could not be told
/// apart on any screen, but would need enormous layers.
const MAX_SIGMA: f32 = 256.0;

/// Smaller ones do not change a single 8-bit color.
const MIN_SIGMA: f32 = 0.01;

/// Shadows that are moved farther than this, in device pixels, are left out. They
/// would need enormous layers for the content that they belong to.
const MAX_OFFSET: f32 = 4096.0;

/// A filter with all lengths in device pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum DeviceFilter {
    /// Standard deviations along x and y.
    Blur([f32; 2]),
    Shadow {
        sigma: [f32; 2],
        offset: [f32; 2],
        /// Premultiplied.
        color: [f32; 4],
    },
    /// With the limits of the result.
    ColorMatrix([f32; 20], ColorRange),
}

impl DeviceFilter {
    fn new(filter: &Filter, transform: Affine, range: ColorRange) -> Option<Self> {
        let Affine { a, b, c, d, .. } = transform;
        // Under a rotation combined with a non-uniform scale, a blur would have to
        // be slanted. This keeps its width and height, but not the slant.
        let sigma = |sigma: f32| {
            [a.hypot(c), b.hypot(d)].map(|scale| {
                let device = (sigma * scale).min(MAX_SIGMA);
                if device >= MIN_SIGMA { device } else { 0.0 }
            })
        };
        Some(match filter {
            Filter::Blur(value) => Self::Blur(sigma(*value)),
            Filter::DropShadow(shadow) => {
                let (x, y) = (shadow.offset.x, shadow.offset.y);
                let offset = [a * x + c * y, b * x + d * y];
                if !offset.iter().all(|v| v.abs() <= MAX_OFFSET) {
                    return None;
                }
                Self::Shadow {
                    sigma: sigma(shadow.blur_sigma),
                    offset,
                    color: shadow.color.premultiplied_in(range),
                }
            }
            Filter::ColorMatrix(matrix) => Self::ColorMatrix(*matrix, range),
            other => unimplemented!("{other:?}"),
        })
    }

    /// Pixels of the source that have an effect on the given ones.
    pub fn reads(&self, area: PixelRect) -> PixelRect {
        self.spread(area, -1.0)
    }

    /// Pixels that the given ones have an effect on.
    pub fn reaches(&self, area: PixelRect) -> PixelRect {
        self.spread(area, 1.0)
    }

    fn spread(&self, r: PixelRect, direction: f32) -> PixelRect {
        // Saturating, because areas can be anything before they are clipped.
        let moved = |r: PixelRect, [left, top, right, bottom]: [i32; 4]| {
            PixelRect::new(
                r.left.saturating_add(left),
                r.top.saturating_add(top),
                r.right.saturating_add(right),
                r.bottom.saturating_add(bottom),
            )
        };
        let blurred = |sigma: &[f32; 2]| {
            let [dx, dy] = sigma.map(|s| {
                // On a smaller copy, a blur reaches a little farther: up to one block for
                // rounding up the kernel, and three for shrinking and enlarging.
                let block = blur_block(s);
                let extra = if block > 1 { 4 * block } else { 0 };
                kernel_radius(f64::from(s)) as i32 + extra
            });
            moved(r, [-dx, -dy, dx, dy])
        };
        match self {
            Self::Blur(sigma) => blurred(sigma),
            Self::Shadow { sigma, offset, .. } => {
                let [dx, dy] = offset.map(|v| v * direction);
                // The offset may lie between pixels.
                let edges = [dx.floor(), dy.floor(), dx.ceil(), dy.ceil()];
                let shadow = moved(blurred(sigma), edges.map(|v| v as i32));
                PixelRect::new(
                    r.left.min(shadow.left),
                    r.top.min(shadow.top),
                    r.right.max(shadow.right),
                    r.bottom.max(shadow.bottom),
                )
            }
            Self::ColorMatrix(..) => r,
        }
    }

    /// Whether pixels that were transparent can become visible, everywhere.
    pub fn fills_transparent(&self) -> bool {
        matches!(self, Self::ColorMatrix(m, _) if m[19] > 0.0)
    }
}

/// Leaves out what cannot be used with this transform.
pub fn device_filters(
    filters: &[Filter],
    transform: Affine,
    range: ColorRange,
) -> Vec<DeviceFilter> {
    let filters = filters.iter();
    filters
        .filter_map(|f| DeviceFilter::new(f, transform, range))
        .collect()
}

/// Whole device pixels that a layer has to include, before its filters are
/// applied. `visible` is what the clips around it let through.
///
/// Computed in `f32` for both renderers: rounding to whole pixels magnifies even
/// the smallest difference.
pub fn layer_region(
    visible: Rect,
    bounds: Option<Rect>,
    transform: Affine,
    filters: &[DeviceFilter],
) -> Rect {
    if visible.is_empty() {
        return Rect::default();
    }
    // Things outside of the visible part can be blurred into it.
    let mut region = PixelRect::round_out(
        f64::from(visible.left),
        f64::from(visible.top),
        f64::from(visible.right),
        f64::from(visible.bottom),
    );
    for filter in filters.iter().rev() {
        region = filter.reads(region);
    }
    let [left, top, right, bottom] =
        [region.left, region.top, region.right, region.bottom].map(|v| v as f32);
    let region = Rect::from_ltrb(left, top, right, bottom);
    match bounds {
        None => region,
        Some(rect) if rect.is_empty() || transform.inverse().is_none() => Rect::default(),
        Some(rect) => {
            let region = transform
                .map_rect_bounds(rect)
                .round_out()
                .intersection(region);
            if region.is_empty() {
                Rect::default()
            } else {
                region
            }
        }
    }
}

/// Blurs up to this standard deviation are done at full size. Lower is faster, but
/// below about 1.3 pixels the small copy no longer holds a smooth blur.
const MAX_DIRECT_SIGMA: f32 = 3.5;

/// How many pixels along an axis the GPU renderer turns into one before it blurs. A
/// power of two, which leaves a standard deviation between about 1.6 and 3.5.
///
/// Here, because layers have to be large enough for it.
pub fn blur_block(sigma: f32) -> i32 {
    let mut block = 1;
    while sigma / block as f32 > MAX_DIRECT_SIGMA {
        block *= 2;
    }
    block
}

/// Pixels on each side that a blur takes into account.
pub fn kernel_radius(sigma: f64) -> u32 {
    (3.0 * sigma).ceil() as u32
}

/// What is outside of the content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    Transparent,
    /// The content again, as in a mirror. The result has the same size.
    Mirror,
}

/// Premultiplied colors, not rounded.
pub(crate) struct Colors {
    pub region: PixelRect,
    pub data: Vec<[f64; 4]>,
}

impl Colors {
    fn generate(region: PixelRect, mut color: impl FnMut(i32, i32) -> [f64; 4]) -> Self {
        let mut data = Vec::with_capacity(region.width() as usize * region.height() as usize);
        for y in region.top..region.bottom {
            for x in region.left..region.right {
                data.push(color(x, y));
            }
        }
        Self { region, data }
    }

    fn get(&self, x: i32, y: i32, edge: Edge) -> [f64; 4] {
        let r = self.region;
        let (width, height) = (r.width() as i32, r.height() as i32);
        let (mut column, mut row) = (x - r.left, y - r.top);
        let is_inside = (0..width).contains(&column) && (0..height).contains(&row);
        if !is_inside {
            if edge == Edge::Transparent || r.is_empty() {
                return [0.0; 4];
            }
            let mirror = |v: i32, size: i32| {
                let v = v.rem_euclid(2 * size);
                v.min(2 * size - 1 - v)
            };
            (column, row) = (mirror(column, width), mirror(row, height));
        }
        self.data[row as usize * width as usize + column as usize]
    }

    /// Between pixels. Pixel centers are at half coordinates.
    fn interpolate(&self, x: f64, y: f64, edge: Edge) -> [f64; 4] {
        let (x, y) = (x - 0.5, y - 0.5);
        let (left, top) = (x.floor(), y.floor());
        let pixel = |dx: i32, dy: i32| self.get(left as i32 + dx, top as i32 + dy, edge);
        let upper = mix(pixel(0, 0), pixel(1, 0), x - left);
        let lower = mix(pixel(0, 1), pixel(1, 1), x - left);
        mix(upper, lower, y - top)
    }

    /// `needed` is only a hint: the rest of the result does not matter.
    pub fn filtered(self, filter: &DeviceFilter, edge: Edge, needed: PixelRect) -> Self {
        let region = match edge {
            Edge::Transparent => filter.reaches(self.region).intersection(needed),
            Edge::Mirror => self.region,
        };
        match filter {
            DeviceFilter::Blur(sigma) => self.blurred(*sigma, region, edge),
            DeviceFilter::Shadow {
                sigma,
                offset,
                color,
            } => {
                let blurred_region = match edge {
                    Edge::Transparent => DeviceFilter::Blur(*sigma)
                        .reaches(self.region)
                        .intersection(filter.reads(region)),
                    Edge::Mirror => region,
                };
                let blurred = self.blurred(*sigma, blurred_region, edge);
                let color = color.map(f64::from);
                let [dx, dy] = offset.map(f64::from);
                Self::generate(region, |x, y| {
                    let (center_x, center_y) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                    let shadow = blurred.interpolate(center_x - dx, center_y - dy, edge)[3];
                    let source = self.get(x, y, edge);
                    // The source on top of the shadow.
                    [0, 1, 2, 3].map(|i| source[i] + color[i] * shadow * (1.0 - source[3]))
                })
            }
            DeviceFilter::ColorMatrix(matrix, range) => Self::generate(region, |x, y| {
                apply_matrix(matrix, *range, self.get(x, y, edge))
            }),
        }
    }

    /// The definition: a weighted average along x, and another one along y.
    fn blurred(&self, sigma: [f32; 2], region: PixelRect, edge: Edge) -> Self {
        let [kernel_x, kernel_y] = sigma.map(|s| kernel(f64::from(s)));
        // `position` is between the edges `first` and `last` of the source, or not.
        let average = |kernel: &[f64],
                       position: i32,
                       [first, last]: [i32; 2],
                       color: &dyn Fn(i32) -> [f64; 4]| {
            let radius = kernel.len() as i32 / 2;
            let (mut from, mut to) = (position - radius, position + radius + 1);
            if edge == Edge::Transparent {
                // The rest would only add zeros.
                (from, to) = (from.max(first), to.min(last));
            }
            let mut sum = [0.0; 4];
            for i in from..to {
                let weight = kernel[(i - position + radius) as usize];
                for (s, c) in sum.iter_mut().zip(color(i)) {
                    *s += weight * c;
                }
            }
            sum
        };
        let source = self.region;
        let mut rows = source;
        (rows.left, rows.right) = (region.left, region.right);
        if edge == Edge::Transparent {
            let radius = kernel_y.len() as i32 / 2;
            rows.top = rows.top.max(region.top - radius);
            rows.bottom = rows.bottom.min(region.bottom + radius);
        }
        let columns = [source.left, source.right];
        let horizontal = Self::generate(rows, |x, y| {
            average(&kernel_x, x, columns, &|i| self.get(i, y, edge))
        });
        Self::generate(region, |x, y| {
            average(&kernel_y, y, [rows.top, rows.bottom], &|i| {
                horizontal.get(x, i, edge)
            })
        })
    }
}

/// Weights of a Gaussian, adding up to 1. The middle one belongs to the pixel
/// itself.
fn kernel(sigma: f64) -> Vec<f64> {
    let radius = i64::from(kernel_radius(sigma));
    if radius == 0 {
        return vec![1.0];
    }
    let weight = |i: i64| (-(i as f64).powi(2) / (2.0 * sigma * sigma)).exp();
    let sum: f64 = (-radius..=radius).map(weight).sum();
    (-radius..=radius).map(|i| weight(i) / sum).collect()
}

fn apply_matrix(matrix: &[f32; 20], range: ColorRange, [r, g, b, a]: [f64; 4]) -> [f64; 4] {
    let (min, max) = (f64::from(range.min()), f64::from(range.max()));
    let straight = |v: f64| if a > 0.0 { (v / a).min(max) } else { 0.0 };
    let input = [straight(r), straight(g), straight(b), a, 1.0];
    let output = [0, 1, 2, 3].map(|row| {
        let factors = &matrix[row * 5..row * 5 + 5];
        let sum: f64 = factors
            .iter()
            .zip(input)
            .map(|(m, v)| f64::from(*m) * v)
            .sum();
        if row == 3 {
            sum.clamp(0.0, 1.0)
        } else {
            sum.clamp(min, max)
        }
    });
    let alpha = output[3];
    [
        output[0] * alpha,
        output[1] * alpha,
        output[2] * alpha,
        alpha,
    ]
}
