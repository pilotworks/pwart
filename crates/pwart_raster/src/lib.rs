//! CPU renderer. The reference that GPU output is checked against, so it favors
//! clarity over speed. Works in `f64`, which keeps rounding far below what the
//! 8-bit result can show.
#![forbid(unsafe_code)]

mod coverage;
mod shade;

use coverage::{Bounds, Space, box_coverage, rrect_coverage};
use pwart_core::{Affine, BlendMode, Color, Op, Paint, Picture, Pixmap, RRect};

/// Draws `picture` on top of `clear`, or on transparent pixels when `None`.
pub fn render(picture: &Picture, width: u32, height: u32, clear: Option<Color>) -> Pixmap {
    let mut pixmap = Pixmap::new(width, height);
    if let Some(color) = clear {
        let pixel = color.premultiplied().map(|v| to_u8(f64::from(v)));
        pixmap.pixels_mut().fill(pixel);
    }

    let rrect = |id: pwart_core::RRectId| picture.rrects()[id.0 as usize];
    let square = |rect| RRect::uniform(rect, 0.0);
    let mut state = State {
        transform: Affine::IDENTITY,
        clip: Clip {
            bounds: [0.0, 0.0, f64::from(width), f64::from(height)],
            shapes: Vec::new(),
        },
    };
    let mut saved = Vec::new();
    for op in picture.ops() {
        let (outer, inner, paint) = match *op {
            Op::Save => {
                saved.push(state.clone());
                continue;
            }
            Op::Restore => {
                if let Some(previous) = saved.pop() {
                    state = previous;
                }
                continue;
            }
            Op::Concat(inner) => {
                state.transform = inner.then(state.transform);
                continue;
            }
            Op::ClipRect(rect) => {
                state.clip.add(square(rect), state.transform);
                continue;
            }
            Op::ClipRRect(id) => {
                state.clip.add(rrect(id), state.transform);
                continue;
            }
            Op::DrawRect { rect, paint } => (square(rect), None, paint),
            Op::DrawRRect { rrect: id, paint } => (rrect(id), None, paint),
            Op::DrawDRRect {
                outer,
                inner,
                paint,
            } => (rrect(outer), Some(rrect(inner)), paint),
            _ => unimplemented!("{op:?}"),
        };
        let paint = &picture.paints()[paint.0 as usize];
        fill(&mut pixmap, &outer, inner.as_ref(), &state, paint);
    }
    pixmap
}

#[derive(Clone)]
struct State {
    transform: Affine,
    clip: Clip,
}

#[derive(Clone)]
struct Clip {
    /// Intersection of all axis-aligned rects, in device space. Kept as one rect
    /// so that clipping twice along the same edge does not fade it twice.
    bounds: Bounds,
    /// Everything else. Their coverages are multiplied.
    shapes: Vec<(RRect, Space)>,
}

impl Clip {
    fn add(&mut self, shape: RRect, transform: Affine) {
        let space = Space::new(transform);
        let Some(space) = space.filter(|_| !shape.rect.is_empty()) else {
            self.bounds = [0.0; 4];
            return;
        };
        if shape.is_rect() && transform.keeps_axis_alignment() {
            let [left, top, right, bottom] = space.device_bounds(shape.rect, 0.0);
            self.bounds = [
                self.bounds[0].max(left),
                self.bounds[1].max(top),
                self.bounds[2].min(right),
                self.bounds[3].min(bottom),
            ];
        } else {
            self.shapes.push((shape, space));
        }
    }

    fn coverage(&self, device: [f64; 2]) -> f64 {
        let shapes = self.shapes.iter().map(|(shape, space)| {
            let local = space.to_local(device);
            rrect_coverage(shape, local, space)
        });
        box_coverage(self.bounds, device, [1.0, 1.0]) * shapes.product::<f64>()
    }
}

fn fill(pixmap: &mut Pixmap, outer: &RRect, inner: Option<&RRect>, state: &State, paint: &Paint) {
    let Some(space) = Space::new(state.transform) else {
        return;
    };
    // Pixels farther than half a pixel from the shape have no coverage.
    let bounds = space.device_bounds(outer.rect, 1.0);
    let columns = pixel_range(bounds[0], bounds[2], pixmap.width());
    let rows = pixel_range(bounds[1], bounds[3], pixmap.height());
    let width = pixmap.width() as usize;
    for row in rows {
        for column in columns.clone() {
            let device = [column as f64 + 0.5, row as f64 + 0.5];
            let local = space.to_local(device);
            let mut coverage = rrect_coverage(outer, local, &space);
            if let Some(inner) = inner {
                // Subtracting, not multiplying by the inverse: where both edges
                // coincide, this leaves nothing behind.
                coverage = (coverage - rrect_coverage(inner, local, &space)).max(0.0);
            }
            if coverage > 0.0 {
                coverage *= state.clip.coverage(device);
            }
            if coverage > 0.0 {
                let color = shade::color_at(paint, local);
                let pixel = &mut pixmap.pixels_mut()[row * width + column];
                blend(pixel, color, coverage, paint.blend);
            }
        }
    }
}

/// Pixel indices in `0..size` touched by an interval.
fn pixel_range(min: f64, max: f64, size: u32) -> std::ops::Range<usize> {
    let clamp = |v: f64| v.clamp(0.0, f64::from(size)) as usize;
    clamp(min.floor())..clamp(max.ceil())
}

/// Blends one premultiplied color, scaled by `coverage`, onto a pixel.
fn blend(dst: &mut [u8; 4], src: [f64; 4], coverage: f64, mode: BlendMode) {
    let src = src.map(|v| v * coverage);
    for (d, s) in dst.iter_mut().zip(src) {
        let backdrop = f64::from(*d) / 255.0;
        *d = to_u8(match mode {
            BlendMode::SrcOver => s + backdrop * (1.0 - src[3]),
            BlendMode::Plus => s + backdrop,
        });
    }
}

fn to_u8(v: f64) -> u8 {
    // A float to int cast saturates, so values above 1 become 255.
    (v * 255.0).round() as u8
}
