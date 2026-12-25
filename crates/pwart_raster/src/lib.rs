//! CPU renderer, and the path rasterizer it shares with the GPU renderer.
//!
//! The CPU renderer is the reference that GPU output is checked against, so it
//! favors clarity over speed. Works in `f64`, which keeps rounding far below what
//! the 8-bit result can show.
#![forbid(unsafe_code)]

mod blend;
mod coverage;
mod flatten;
mod glyph;
mod mask;
mod shade;
mod stroke;

use std::{mem, rc::Rc};

use blend::{blend, to_u8};
use coverage::{Bounds, Space, box_coverage, rrect_coverage};
pub use flatten::{TOLERANCE, flatten};
pub use glyph::{GlyphPlacement, image_alpha, place_glyphs};
pub use mask::{PixelRect, path_bounds, path_mask, snap_position};
use pwart_core::{
    Affine, Color, LayerPaint, Op, Paint, Path, Picture, Pixmap, RRect, Rect, Shader, Stroke, Style,
};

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
    let path = |id: pwart_core::PathId| &picture.paths()[id.0 as usize];
    let stroke = |id: Option<pwart_core::StrokeId>| id.map(|id| &picture.strokes()[id.0 as usize]);
    let everything = [0.0, 0.0, f64::from(width), f64::from(height)];
    let mut state = State {
        transform: Affine::IDENTITY,
        clip: Clip::new(everything),
    };
    let mut saved = Vec::new();
    for op in picture.ops() {
        let (outer, inner, paint) = match *op {
            Op::Save => {
                saved.push((state.clone(), None));
                continue;
            }
            Op::SaveLayer { bounds, paint } => {
                let region = match bounds {
                    Some(rect) => layer_region(rect, state.transform),
                    None => everything,
                };
                let layer = Layer {
                    below: mem::replace(&mut pixmap, Pixmap::new(width, height)),
                    region,
                    paint,
                };
                saved.push((state.clone(), Some(layer)));
                // The clips so far apply to the finished layer, not to its content.
                state.clip = Clip::new(region);
                continue;
            }
            Op::Restore => {
                if let Some((previous, layer)) = saved.pop() {
                    state = previous;
                    if let Some(layer) = layer {
                        let content = mem::replace(&mut pixmap, layer.below);
                        put_down(
                            &mut pixmap,
                            &content,
                            layer.region,
                            layer.paint,
                            &state.clip,
                        );
                    }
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
                match Mask::new(path(id), None, state.transform, screen) {
                    Some(mask) => state.clip.shapes.push(ClipShape::Mask(Rc::new(mask))),
                    None => state.clip.hide_all(),
                }
                continue;
            }
            Op::DrawPath {
                path: id,
                stroke: pen,
                paint,
            } => {
                let mask = Mask::new(path(id), stroke(pen), state.transform, screen);
                if let Some(mask) = mask {
                    let paint = &picture.paints()[paint.0 as usize];
                    let shape = Shape::Mask(&mask);
                    fill(&mut pixmap, &shape, state.transform, &state.clip, paint);
                }
                continue;
            }
            Op::DrawGlyphs {
                run,
                origin,
                stroke: pen,
                paint,
            } => {
                let run = &picture.glyph_runs()[run.0 as usize];
                // Glyphs are drawn in em units.
                let pen = stroke(pen).map(|stroke| stroke.scaled(1.0 / run.size));
                let paint = &picture.paints()[paint.0 as usize];
                place_glyphs(run, origin, state.transform, |glyph| match glyph {
                    GlyphPlacement::Outline { path, transform } => {
                        if let Some(mask) = Mask::new(&path, pen.as_ref(), transform, screen) {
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
                            style: Style::Fill,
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

/// A layer whose content is still being drawn.
struct Layer {
    /// What was drawn before the layer began.
    below: Pixmap,
    /// Whole pixels. The layer does not exist outside of it.
    region: Bounds,
    paint: LayerPaint,
}

/// Device pixels that a layer with the given local bounds may use. Computed in
/// `f32` like in the GPU renderer: rounding to whole pixels magnifies even the
/// smallest difference.
fn layer_region(bounds: Rect, transform: Affine) -> Bounds {
    if bounds.is_empty() || transform.inverse().is_none() {
        return [0.0; 4];
    }
    let r = transform.map_rect_bounds(bounds).round_out();
    [r.left, r.top, r.right, r.bottom].map(f64::from)
}

/// Blends a finished layer onto what was there before it.
fn put_down(pixmap: &mut Pixmap, layer: &Pixmap, region: Bounds, paint: LayerPaint, clip: &Clip) {
    let width = pixmap.width() as usize;
    for row in pixel_range(region[1], region[3], pixmap.height()) {
        for column in pixel_range(region[0], region[2], pixmap.width()) {
            let coverage = clip.coverage([column as f64 + 0.5, row as f64 + 0.5]);
            if coverage > 0.0 {
                let index = row * width + column;
                let color =
                    layer.pixels()[index].map(|v| f64::from(v) / 255.0 * f64::from(paint.alpha));
                blend(
                    &mut pixmap.pixels_mut()[index],
                    color,
                    coverage,
                    paint.blend,
                );
            }
        }
    }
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
    fn new(bounds: Bounds) -> Self {
        Self {
            bounds,
            shapes: Vec::new(),
        }
    }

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
    fn new(
        path: &Path,
        stroke: Option<&Stroke>,
        transform: Affine,
        screen: PixelRect,
    ) -> Option<Self> {
        transform.inverse()?;
        let transform = snap_position(transform);
        let region = path_bounds(path, stroke, transform).intersection(screen);
        (!region.is_empty()).then(|| Self {
            region,
            data: path_mask(path, stroke, transform, region),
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
