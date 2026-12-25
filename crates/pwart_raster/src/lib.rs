//! CPU renderer, and the path rasterizer it shares with the GPU renderer.
//!
//! The CPU renderer is the reference that GPU output is checked against, so it
//! favors clarity over speed. Works in `f64`, which keeps rounding far below what
//! the 8-bit result can show.
#![forbid(unsafe_code)]

mod blend;
mod coverage;
mod filter;
mod flatten;
mod glyph;
mod mask;
mod shade;
mod shrink;
mod stroke;
mod tiles;

use std::{mem, rc::Rc};

use blend::{blend, to_u8};
use coverage::{Bounds, Space, box_coverage, rrect_coverage, shadow_coverage};
use filter::{Colors, Edge};
pub use filter::{DeviceFilter, blur_block, device_filters, kernel_radius, layer_region};
pub use flatten::{TOLERANCE, flatten};
pub use glyph::{GlyphPlacement, image_alpha, place_glyphs};
pub use mask::{
    PixelRect, WorkLimit, path_bounds, path_mask, path_mask_within, snap_position, stroke_reach,
};
use pwart_core::{
    Affine, BlendMode, Color, Op, Paint, Path, Picture, Pixmap, RRect, Rect, Shader, Stroke, Style,
};
pub use shrink::{ShrinkFactors, prepare_images, shrink_factors, shrunk_paint};
pub use tiles::{PathTile, TILE_SIZE, TiledPath, tile_path};

/// Draws `picture` on top of `clear`, or on transparent pixels when `None`.
pub fn render(picture: &Picture, width: u32, height: u32, clear: Option<Color>) -> Pixmap {
    let screen = Rect::from_ltrb(0.0, 0.0, width as f32, height as f32);
    let mut surface = Surface::new(screen);
    if let Some(color) = clear {
        let pixel = color.premultiplied().map(|v| to_u8(f64::from(v)));
        surface.pixmap.pixels_mut().fill(pixel);
    }

    let rrect = |id: pwart_core::RRectId| picture.rrects()[id.0 as usize];
    let square = |rect| RRect::uniform(rect, 0.0);
    let path = |id: pwart_core::PathId| &picture.paths()[id.0 as usize];
    let stroke = |id: Option<pwart_core::StrokeId>| id.map(|id| &picture.strokes()[id.0 as usize]);
    let mut state = State {
        transform: Affine::IDENTITY,
        clip: Clip::new(screen),
    };
    let mut saved = Vec::new();
    for op in picture.ops() {
        let (outer, inner, paint) = match *op {
            Op::Save => {
                saved.push((state.clone(), None));
                continue;
            }
            Op::SaveLayer { bounds, paint } => {
                let paint = &picture.layers()[paint.0 as usize];
                let filters = device_filters(&paint.filters, state.transform);
                let region = layer_region(state.clip.visible, bounds, state.transform, &filters);
                let layer = Layer {
                    below: mem::replace(&mut surface, Surface::new(region)),
                    filters,
                    alpha: paint.alpha,
                    blend: paint.blend,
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
                        let content = mem::replace(&mut surface, layer.below);
                        let content =
                            content.with_filters(&layer.filters, layer.blend, state.clip.visible);
                        let coverage = |p| state.clip.coverage(p);
                        surface.put_down(&content, layer.alpha, layer.blend, coverage);
                    }
                }
                continue;
            }
            Op::FilterBackdrop { shape, filters } => {
                let filters = &picture.filters()[filters.0 as usize];
                let filters = device_filters(filters, state.transform);
                let shape = rrect(shape);
                if let Some(space) = Space::new(state.transform) {
                    let area = state.transform.map_rect_bounds(shape.rect).round_out();
                    let copy = surface.cropped(area).filtered(&filters, Edge::Mirror, area);
                    surface.put_down(&copy, 1.0, BlendMode::Src, |p| {
                        rrect_coverage(&shape, space.to_local(p), &space) * state.clip.coverage(p)
                    });
                }
                continue;
            }
            Op::DrawBoxShadow {
                caster,
                shape,
                sigma,
                is_inset,
                paint,
            } => {
                let shape = Shape::Shadow {
                    caster: &rrect(caster),
                    shape: &rrect(shape),
                    sigma: f64::from(sigma),
                    is_inset,
                };
                let paint = &picture.paints()[paint.0 as usize];
                fill(&mut surface, &shape, state.transform, &state.clip, paint);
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
                match Mask::new(path(id), None, state.transform, surface.region) {
                    Some(mask) => state.clip.add_mask(mask),
                    None => state.clip.hide_all(),
                }
                continue;
            }
            Op::DrawPath {
                path: id,
                stroke: pen,
                paint,
            } => {
                let mask = Mask::new(path(id), stroke(pen), state.transform, surface.region);
                if let Some(mask) = mask {
                    let paint = &picture.paints()[paint.0 as usize];
                    let shape = Shape::Mask(&mask);
                    fill(&mut surface, &shape, state.transform, &state.clip, paint);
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
                        if let Some(mask) =
                            Mask::new(&path, pen.as_ref(), transform, surface.region)
                        {
                            let shape = Shape::Mask(&mask);
                            fill(&mut surface, &shape, state.transform, &state.clip, paint);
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
                        fill(&mut surface, &shape, transform, &state.clip, &paint);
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
        fill(&mut surface, &shape, state.transform, &state.clip, paint);
    }
    surface.pixmap
}

/// A layer whose content is still being drawn.
struct Layer {
    /// What was drawn before the layer began.
    below: Surface,
    filters: Vec<DeviceFilter>,
    alpha: f32,
    blend: BlendMode,
}

fn pixel_rect(rect: Rect) -> PixelRect {
    let [left, top, right, bottom] = [rect.left, rect.top, rect.right, rect.bottom].map(f64::from);
    PixelRect::round_out(left, top, right, bottom)
}

/// Pixels for a part of device space. Layers with filters reach beyond the screen.
struct Surface {
    region: PixelRect,
    pixmap: Pixmap,
}

impl Surface {
    /// Transparent. `region` has whole coordinates.
    fn new(region: Rect) -> Self {
        let region = pixel_rect(region);
        Self {
            region,
            pixmap: Pixmap::new(region.width(), region.height()),
        }
    }

    /// Index of a pixel inside of the region.
    fn index(&self, column: i32, row: i32) -> usize {
        let (x, y) = (column - self.region.left, row - self.region.top);
        y as usize * self.region.width() as usize + x as usize
    }

    /// A copy of the part inside of `area`.
    fn cropped(&self, area: Rect) -> Self {
        // Before anything is allocated, because the area can be enormous.
        let region = pixel_rect(area).intersection(self.region);
        let mut copy = Self {
            region,
            pixmap: Pixmap::new(region.width(), region.height()),
        };
        for row in region.top..region.bottom {
            for column in region.left..region.right {
                let index = copy.index(column, row);
                copy.pixmap.pixels_mut()[index] = self.pixmap.pixels()[self.index(column, row)];
            }
        }
        copy
    }

    /// The content of a finished layer, filtered, as far as it can be seen.
    fn with_filters(self, filters: &[DeviceFilter], blend: BlendMode, visible: Rect) -> Self {
        let fills_transparent = filters.iter().any(DeviceFilter::fills_transparent);
        let is_plain = filters.is_empty() || fills_transparent;
        if is_plain || !blend.ignores_transparent_source() {
            return self.filtered(filters, Edge::Transparent, visible);
        }
        // Saves a lot of time: the region also has room for everything that could
        // have been blurred into view.
        let content = self.content_bounds();
        self.cropped(content)
            .filtered(filters, Edge::Transparent, visible)
    }

    /// Contains every pixel that is not transparent.
    fn content_bounds(&self) -> Rect {
        let mut bounds: Option<Rect> = None;
        for row in self.region.top..self.region.bottom {
            for column in self.region.left..self.region.right {
                if self.pixmap.pixels()[self.index(column, row)] != [0; 4] {
                    let pixel = Rect::from_xywh(column as f32, row as f32, 1.0, 1.0);
                    bounds = Some(bounds.map_or(pixel, |b| b.union(pixel)));
                }
            }
        }
        bounds.unwrap_or_default()
    }

    fn filtered(self, filters: &[DeviceFilter], edge: Edge, wanted: Rect) -> Self {
        if filters.is_empty() || self.region.is_empty() {
            return self;
        }
        let mut colors = Colors {
            region: self.region,
            data: self
                .pixmap
                .pixels()
                .iter()
                .map(|p| p.map(|v| f64::from(v) / 255.0))
                .collect(),
        };
        // What each filter has to produce for the ones after it.
        let mut needed = vec![pixel_rect(wanted)];
        for filter in filters.iter().skip(1).rev() {
            needed.push(filter.reads(needed[needed.len() - 1]));
        }
        for (filter, needed) in filters.iter().zip(needed.into_iter().rev()) {
            colors = colors.filtered(filter, edge, needed);
        }
        let mut pixmap = Pixmap::new(colors.region.width(), colors.region.height());
        for (pixel, color) in pixmap.pixels_mut().iter_mut().zip(&colors.data) {
            *pixel = color.map(to_u8);
        }
        Self {
            region: colors.region,
            pixmap,
        }
    }

    /// Blends a finished layer onto this one.
    fn put_down(
        &mut self,
        layer: &Self,
        alpha: f32,
        mode: BlendMode,
        coverage: impl Fn([f64; 2]) -> f64,
    ) {
        let common = self.region.intersection(layer.region);
        for row in common.top..common.bottom {
            for column in common.left..common.right {
                let coverage = coverage([f64::from(column) + 0.5, f64::from(row) + 0.5]);
                if coverage > 0.0 {
                    let color = layer.pixmap.pixels()[layer.index(column, row)]
                        .map(|v| f64::from(v) / 255.0 * f64::from(alpha));
                    let index = self.index(column, row);
                    blend(&mut self.pixmap.pixels_mut()[index], color, coverage, mode);
                }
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
    /// Contains every pixel the clips let through. Computed exactly like in the GPU
    /// renderer, because the size of layers depends on it.
    visible: Rect,
}

#[derive(Clone)]
enum ClipShape {
    RRect(RRect, Space),
    Mask(Rc<Mask>),
}

impl Clip {
    fn new(region: Rect) -> Self {
        let Rect {
            left,
            top,
            right,
            bottom,
        } = region;
        Self {
            bounds: [left, top, right, bottom].map(f64::from),
            shapes: Vec::new(),
            visible: region,
        }
    }

    fn add(&mut self, shape: RRect, transform: Affine) {
        let usable = Space::new(transform).zip(transform.inverse());
        let Some((space, inverse)) = usable.filter(|_| !shape.rect.is_empty()) else {
            self.hide_all();
            return;
        };
        let [dx, dy] = inverse.row_lengths();
        let bounds = transform.map_rect_bounds(shape.rect.outset(dx, dy));
        self.visible = self.visible.intersection(bounds);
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

    fn add_mask(&mut self, mask: Mask) {
        let r = mask.region;
        let [left, top, right, bottom] = [r.left, r.top, r.right, r.bottom].map(|v| v as f32);
        let bounds = Rect::from_ltrb(left, top, right, bottom);
        self.visible = self.visible.intersection(bounds);
        self.shapes.push(ClipShape::Mask(Rc::new(mask)));
    }

    fn hide_all(&mut self) {
        self.bounds = [0.0; 4];
        self.visible = Rect::default();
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
        let (x, y) = (x.floor() as i32, y.floor() as i32);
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
    Shadow {
        caster: &'a RRect,
        shape: &'a RRect,
        sigma: f64,
        is_inset: bool,
    },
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
            Self::Shadow {
                shape,
                is_inset: true,
                ..
            } => space.device_bounds(shape.rect, 1.0),
            // Farther away, less than half a step of an 8-bit color is left.
            Self::Shadow { caster, sigma, .. } => {
                let reach = 3.0 * *sigma as f32;
                space.device_bounds(caster.rect.outset(reach, reach), 1.0)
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
            Self::Shadow {
                caster,
                shape,
                sigma,
                is_inset,
            } => {
                let shadow = shadow_coverage(caster, *sigma, local, space);
                let shape = rrect_coverage(shape, local, space);
                if *is_inset {
                    (1.0 - shadow) * shape
                } else {
                    shadow * (1.0 - shape)
                }
            }
        }
    }
}

/// `transform` belongs to the paint, and to the shape unless it is a mask.
fn fill(surface: &mut Surface, shape: &Shape<'_>, transform: Affine, clip: &Clip, paint: &Paint) {
    let Some(space) = Space::new(transform) else {
        return;
    };
    let [left, top, right, bottom] = shape.bounds(&space);
    let region = PixelRect::round_out(left, top, right, bottom).intersection(surface.region);
    if region.is_empty() {
        return;
    }
    let shrunk = shrink_factors(paint, transform).and_then(|f| shrunk_paint(paint, f));
    let paint = shrunk.as_ref().unwrap_or(paint);
    for row in region.top..region.bottom {
        for column in region.left..region.right {
            let device = [f64::from(column) + 0.5, f64::from(row) + 0.5];
            let local = space.to_local(device);
            let mut coverage = shape.coverage(device, local, &space);
            if coverage > 0.0 {
                coverage *= clip.coverage(device);
            }
            if coverage > 0.0 {
                let color = shade::color_at(paint, local);
                let index = surface.index(column, row);
                let pixel = &mut surface.pixmap.pixels_mut()[index];
                blend(pixel, color, coverage, paint.blend);
            }
        }
    }
}
