//! CPU renderer, and the path rasterizer it shares with the GPU renderer.
//!
//! The CPU renderer is the reference that GPU output is checked against, so it
//! favors clarity over speed. Works in `f64`, which keeps rounding far below what
//! the 8-bit result can show.
#![forbid(unsafe_code)]

mod coverage;
mod flatten;
mod glyph;
mod mask;
mod shade;

use std::rc::Rc;

use coverage::{Bounds, Space, box_coverage, rrect_coverage};
pub use flatten::{TOLERANCE, flatten};
pub use glyph::{GlyphPlacement, image_alpha, place_glyphs};
pub use mask::{PixelRect, fill_mask, path_bounds, snap_position};
use pwart_core::{Affine, BlendMode, Color, Op, Paint, Path, Picture, Pixmap, RRect, Rect, Shader};

/// Draws `picture` on top of `clear`, or on transparent pixels when `None`.
pub fn render(picture: &Picture, width: u32, height: u32, clear: Option<Color>) -> Pixmap {
    let mut pixmap = Pixmap::new(width, height);
    if let Some(color) = clear {
        let pixel = color.premultiplied().map(|v| to_u8(f64::from(v)));
        pixmap.pixels_mut().fill(pixel);
    }

    let rrect = |id: pwart_core::RRectId| picture.rrects()[id.0 as usize];
    let square = |rect| RRect::uniform(rect, 0.0);
    let screen = PixelRect::round_out(0.0, 0.0, f64::from(width), f64::from(height));
    let mask = |id: pwart_core::PathId, transform| {
        Mask::new(&picture.paths()[id.0 as usize], transform, screen)
    };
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
            Op::ClipPath(id) => {
                match mask(id, state.transform) {
                    Some(mask) => state.clip.shapes.push(ClipShape::Mask(Rc::new(mask))),
                    None => state.clip.hide_all(),
                }
                continue;
            }
            Op::DrawPath { path, paint } => {
                if let Some(mask) = mask(path, state.transform) {
                    let paint = &picture.paints()[paint.0 as usize];
                    let shape = Shape::Mask(&mask);
                    fill(&mut pixmap, &shape, state.transform, &state.clip, paint);
                }
                continue;
            }
            Op::DrawGlyphs { run, origin, paint } => {
                let run = &picture.glyph_runs()[run.0 as usize];
                let paint = &picture.paints()[paint.0 as usize];
                place_glyphs(run, origin, state.transform, |glyph| match glyph {
                    GlyphPlacement::Outline { path, transform } => {
                        if let Some(mask) = Mask::new(&path, transform, screen) {
                            let shape = Shape::Mask(&mask);
                            fill(&mut pixmap, &shape, state.transform, &state.clip, paint);
                        }
                    }
                    GlyphPlacement::Image { image, transform } => {
                        let (width, height) = (image.width() as f32, image.height() as f32);
                        let outer = square(Rect::from_ltrb(0.0, 0.0, width, height));
                        let shape = Shape::RRect {
                            outer: &outer,
                            inner: None,
                        };
                        let paint = Paint {
                            shader: Shader::image(image),
                            alpha: image_alpha(paint),
                            blend: paint.blend,
                        };
                        fill(&mut pixmap, &shape, transform, &state.clip, &paint);
                    }
                });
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
        let shape = Shape::RRect {
            outer: &outer,
            inner: inner.as_ref(),
        };
        fill(&mut pixmap, &shape, state.transform, &state.clip, paint);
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
    shapes: Vec<ClipShape>,
}

#[derive(Clone)]
enum ClipShape {
    RRect(RRect, Space),
    Mask(Rc<Mask>),
}

impl Clip {
    fn add(&mut self, shape: RRect, transform: Affine) {
        let space = Space::new(transform);
        let Some(space) = space.filter(|_| !shape.rect.is_empty()) else {
            self.hide_all();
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
            self.shapes.push(ClipShape::RRect(shape, space));
        }
    }

    fn hide_all(&mut self) {
        self.bounds = [0.0; 4];
    }

    fn coverage(&self, device: [f64; 2]) -> f64 {
        let shapes = self.shapes.iter().map(|shape| match shape {
            ClipShape::RRect(rrect, space) => rrect_coverage(rrect, space.to_local(device), space),
            ClipShape::Mask(mask) => mask.coverage(device),
        });
        box_coverage(self.bounds, device, [1.0, 1.0]) * shapes.product::<f64>()
    }
}

/// Coverage of a path in device space.
struct Mask {
    region: PixelRect,
    data: Vec<u8>,
}

impl Mask {
    /// `None` when nothing is visible on screen.
    fn new(path: &Path, transform: Affine, screen: PixelRect) -> Option<Self> {
        transform.inverse()?;
        let transform = snap_position(transform);
        let region = path_bounds(path, transform).intersection(screen);
        (!region.is_empty()).then(|| Self {
            region,
            data: fill_mask(path, transform, region),
        })
    }

    /// Coverage of the pixel around a point.
    fn coverage(&self, [x, y]: [f64; 2]) -> f64 {
        let PixelRect {
            left,
            top,
            right,
            bottom,
        } = self.region;
        let (x, y) = (x as i32, y as i32);
        if !(left..right).contains(&x) || !(top..bottom).contains(&y) {
            return 0.0;
        }
        let index = (y - top) as usize * self.region.width() as usize + (x - left) as usize;
        f64::from(self.data[index]) / 255.0
    }
}

enum Shape<'a> {
    RRect {
        outer: &'a RRect,
        inner: Option<&'a RRect>,
    },
    Mask(&'a Mask),
}

impl Shape<'_> {
    /// Contains every pixel with any coverage.
    fn bounds(&self, space: &Space) -> Bounds {
        match self {
            // Pixels farther than half a pixel from the shape have no coverage.
            Self::RRect { outer, .. } => space.device_bounds(outer.rect, 1.0),
            Self::Mask(mask) => {
                let r = mask.region;
                [r.left, r.top, r.right, r.bottom].map(f64::from)
            }
        }
    }

    fn coverage(&self, device: [f64; 2], local: [f64; 2], space: &Space) -> f64 {
        match self {
            Self::RRect { outer, inner } => {
                let hole = inner.map_or(0.0, |inner| rrect_coverage(inner, local, space));
                // Subtracting, not multiplying by the inverse: where both edges
                // coincide, this leaves nothing behind.
                (rrect_coverage(outer, local, space) - hole).max(0.0)
            }
            Self::Mask(mask) => mask.coverage(device),
        }
    }
}

/// `transform` belongs to the paint, and to the shape unless it is a mask.
fn fill(pixmap: &mut Pixmap, shape: &Shape<'_>, transform: Affine, clip: &Clip, paint: &Paint) {
    let Some(space) = Space::new(transform) else {
        return;
    };
    let bounds = shape.bounds(&space);
    let columns = pixel_range(bounds[0], bounds[2], pixmap.width());
    let rows = pixel_range(bounds[1], bounds[3], pixmap.height());
    let width = pixmap.width() as usize;
    for row in rows {
        for column in columns.clone() {
            let device = [column as f64 + 0.5, row as f64 + 0.5];
            let local = space.to_local(device);
            let mut coverage = shape.coverage(device, local, &space);
            if coverage > 0.0 {
                coverage *= clip.coverage(device);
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
