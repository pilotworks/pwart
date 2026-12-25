//! Where commands can have an effect. Used to skip what is not visible, and to find
//! out which pixels change.

use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

use pwart_core::{Affine, GlyphRun, Op, Path, Picture, Point, PositionedGlyph, Rect};
use pwart_raster::{GlyphPlacement, place_glyphs, stroke_reach};

/// Remembers how large glyph runs are. Finding out takes a look at every glyph, but
/// runs are usually used again when a picture is recorded anew.
#[derive(Default)]
pub(crate) struct RunBounds {
    entries: HashMap<Key, Entry>,
    /// Size at which entries are checked for being out of date.
    next_sweep: usize,
}

/// The address identifies the glyphs, because `Entry` keeps it from being used again.
#[derive(PartialEq, Eq, Hash)]
struct Key {
    glyphs: usize,
    font_id: u64,
    size: u32,
    /// Selects the images of a font that has any.
    device_size: u32,
}

struct Entry {
    glyphs: Weak<[PositionedGlyph]>,
    /// In local units, from the origin of the run. `None` if nothing is visible.
    bounds: Option<Rect>,
}

impl RunBounds {
    fn get(&mut self, run: &GlyphRun, transform: Affine) -> Option<Rect> {
        let Affine { a, b, c, d, .. } = transform;
        let device_size = run.size * a.hypot(b).max(c.hypot(d));
        let key = Key {
            glyphs: Arc::as_ptr(&run.glyphs).cast::<PositionedGlyph>() as usize,
            font_id: run.font.id(),
            size: run.size.to_bits(),
            device_size: device_size.to_bits(),
        };
        if let Some(entry) = self.entries.get(&key) {
            return entry.bounds;
        }
        if self.entries.len() >= self.next_sweep {
            self.entries.retain(|_, e| e.glyphs.strong_count() > 0);
            self.next_sweep = (self.entries.len() * 2).max(1024);
        }
        let bounds = measure(run, device_size);
        let glyphs = Arc::downgrade(&run.glyphs);
        self.entries.insert(key, Entry { glyphs, bounds });
        bounds
    }
}

/// `device_size` is the font size in pixels.
fn measure(run: &GlyphRun, device_size: f32) -> Option<Rect> {
    let to_device = Affine::scale(device_size / run.size, device_size / run.size);
    let to_local = to_device.inverse()?;
    let mut bounds: Option<Rect> = None;
    place_glyphs(run, Point::default(), to_device, |glyph| {
        let rect = match &glyph {
            GlyphPlacement::Outline { path, transform } => transform.map_rect_bounds(path.bounds()),
            GlyphPlacement::Image { image, transform } => {
                let size = Rect::from_ltrb(0.0, 0.0, image.width() as f32, image.height() as f32);
                transform.map_rect_bounds(size)
            }
        };
        bounds = Some(bounds.map_or(rect, |b| b.union(rect)));
    });
    // Glyphs are moved by up to half a pixel, here and when they are drawn.
    Some(to_local.map_rect_bounds(bounds?.outset(0.5, 0.5)))
}

/// A transform, and what is needed of it for every command.
#[derive(Clone, Copy)]
pub(crate) struct Placement {
    pub transform: Affine,
    /// `None` if nothing can be drawn with the transform.
    pub units_per_pixel: Option<[f32; 2]>,
}

impl Placement {
    pub fn new(transform: Affine) -> Self {
        Self {
            transform,
            units_per_pixel: transform.inverse().map(Affine::row_lengths),
        }
    }
}

/// Contains every device pixel that a drawing command changes, regardless of clips.
/// `None` if there are none, or if the command does not draw.
///
/// May be too large, but never too small.
pub(crate) fn op_bounds(
    op: &Op,
    picture: &Picture,
    placement: &Placement,
    runs: &mut RunBounds,
) -> Option<Rect> {
    let transform = placement.transform;
    let rrect = |id: pwart_core::RRectId| picture.rrects()[id.0 as usize].rect;
    let reach = |id: Option<pwart_core::StrokeId>| {
        id.map_or(0.0, |id| {
            stroke_reach(&picture.strokes()[id.0 as usize]) as f32
        })
    };
    let (rect, reach) = match *op {
        Op::DrawRect { rect, .. } => (rect, 0.0),
        Op::DrawRRect { rrect: id, .. } | Op::FilterBackdrop { shape: id, .. } => (rrect(id), 0.0),
        Op::DrawDRRect { outer, .. } => (rrect(outer), 0.0),
        Op::DrawPath { path, stroke, .. } => (path_bounds(picture, path), reach(stroke)),
        Op::DrawBoxShadow {
            shape,
            is_inset: true,
            ..
        } => (rrect(shape), 0.0),
        Op::DrawBoxShadow { caster, sigma, .. } => (rrect(caster), 3.0 * sigma),
        Op::DrawGlyphs {
            run,
            origin,
            stroke,
            ..
        } => {
            let run = &picture.glyph_runs()[run.0 as usize];
            let bounds = runs.get(run, transform)?;
            let placed = Affine::translate(origin.x, origin.y).map_rect_bounds(bounds);
            (placed, reach(stroke))
        }
        _ => return None,
    };
    let [dx, dy] = placement.units_per_pixel?.map(|unit| unit + reach);
    let bounds = transform.map_rect_bounds(rect.outset(dx, dy));
    // Rounding, and moving glyphs to where a mask already exists.
    let bounds = bounds.outset(1.0, 1.0);
    // Something that is too large to compute with may be anywhere.
    let anywhere = Rect::from_ltrb(f32::MIN, f32::MIN, f32::MAX, f32::MAX);
    Some(if bounds.is_finite() { bounds } else { anywhere })
}

fn path_bounds(picture: &Picture, id: pwart_core::PathId) -> Rect {
    let path: &Path = &picture.paths()[id.0 as usize];
    path.bounds()
}

#[cfg(test)]
mod tests {
    use pwart_core::{Canvas, Color, Paint};
    use pwart_testing::{random_picture, strange_picture};

    use super::*;

    /// Draws every command on its own and checks that no pixel outside changes.
    #[test]
    fn nothing_is_drawn_outside_of_the_bounds() {
        let mut runs = RunBounds::default();
        let mut checked = 0;
        for seed in 0..60 {
            let picture = random_picture(seed, 120.0, 90.0, 30);
            let mut transform = Affine::translate(20.0, 20.0);
            let mut saved = Vec::new();
            for op in picture.ops() {
                match op {
                    Op::Save | Op::SaveLayer { .. } => saved.push(transform),
                    Op::Restore => transform = saved.pop().unwrap_or(transform),
                    Op::Concat(inner) => transform = inner.then(transform),
                    _ => {}
                }
                let Some(alone) = redrawn(op, &picture, transform) else {
                    continue;
                };
                checked += 1;
                let bounds = op_bounds(op, &picture, &Placement::new(transform), &mut runs);
                let image = pwart_raster::render(&alone, 160, 130, None);
                for (i, pixel) in image.pixels().iter().enumerate() {
                    let (x, y) = ((i % 160) as f32, (i / 160) as f32);
                    let area = Rect::from_xywh(x, y, 1.0, 1.0);
                    let is_inside = bounds.is_some_and(|b| b.intersects(area));
                    assert!(is_inside || pixel[3] == 0, "seed {seed}, {op:?}, {x}, {y}");
                }
            }
        }
        assert!(checked > 500, "only {checked} commands");
    }

    /// A picture with only this command, in a solid color.
    fn redrawn(op: &Op, picture: &Picture, transform: Affine) -> Option<Picture> {
        let mut canvas = Canvas::new(Rect::from_ltrb(0.0, 0.0, 160.0, 130.0));
        canvas.concat(transform);
        let ink = Paint::fill(Color::BLACK);
        let pen = |id: Option<pwart_core::StrokeId>| match id {
            Some(id) => ink
                .clone()
                .with_stroke(picture.strokes()[id.0 as usize].clone()),
            None => ink.clone(),
        };
        let rrect = |id: pwart_core::RRectId| picture.rrects()[id.0 as usize];
        match *op {
            Op::DrawRect { rect, .. } => canvas.draw_rect(rect, &ink),
            Op::DrawRRect { rrect: id, .. } => canvas.draw_rrect(&rrect(id), &ink),
            Op::DrawDRRect { outer, inner, .. } => {
                canvas.draw_drrect(&rrect(outer), &rrect(inner), &ink);
            }
            Op::DrawPath { path, stroke, .. } => {
                canvas.draw_path(&picture.paths()[path.0 as usize], &pen(stroke));
            }
            Op::DrawGlyphs {
                run,
                origin,
                stroke,
                ..
            } => canvas.draw_glyphs(&picture.glyph_runs()[run.0 as usize], origin, &pen(stroke)),
            Op::DrawBoxShadow {
                caster,
                shape,
                sigma,
                is_inset,
                ..
            } => {
                let shadow = pwart_core::BoxShadow {
                    offset: Point::default(),
                    blur_sigma: sigma,
                    spread: 0.0,
                    color: Color::BLACK,
                    inset: is_inset,
                };
                // Same extent as in the picture, with the box itself out of the way.
                let shape = if is_inset { shape } else { caster };
                canvas.draw_box_shadow(&rrect(shape), &shadow);
            }
            _ => return None,
        }
        Some(canvas.finish())
    }

    #[test]
    fn strange_commands_have_usable_bounds() {
        let mut runs = RunBounds::default();
        let placement = Placement::new(Affine::IDENTITY);
        for seed in 0..300 {
            let picture = strange_picture(seed);
            for op in picture.ops() {
                if let Some(bounds) = op_bounds(op, &picture, &placement, &mut runs) {
                    assert!(bounds.is_finite(), "{op:?}: {bounds:?}");
                }
            }
        }
    }
}
