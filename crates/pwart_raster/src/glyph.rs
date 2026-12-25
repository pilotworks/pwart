use pwart_core::{Affine, GlyphRun, Image, Paint, Path, Point, Shader};

/// Glyphs larger than this many device pixels are drawn exactly where they are.
/// Rounding would become visible as shaking when they move, and they are rare
/// enough to do without the reuse.
const MAX_SNAPPED_SIZE: f32 = 128.0;

/// Positions per pixel along the line. Letters would be spaced unevenly with
/// whole pixels only, and every further position costs another mask per glyph.
const SUBPIXEL_STEPS: f32 = 4.0;

/// How to draw one glyph.
pub enum GlyphPlacement {
    /// Fill the path. The transform goes from em units to device space.
    Outline { path: Path, transform: Affine },
    /// Draw the whole image. The transform goes from image pixels to device
    /// space.
    Image { image: Image, transform: Affine },
}

/// Calls `draw` for every glyph of a run that has something to show.
///
/// Shared by both renderers, because rounding positions is part of what drawing
/// glyphs means.
pub fn place_glyphs(
    run: &GlyphRun,
    origin: Point,
    transform: Affine,
    mut draw: impl FnMut(GlyphPlacement),
) {
    let Affine { a, b, c, d, .. } = transform;
    let device_size = run.size * a.hypot(b).max(c.hypot(d));
    if transform.inverse().is_none() || !device_size.is_finite() {
        return;
    }
    for glyph in run.glyphs.iter() {
        let (x, y) = (origin.x + glyph.offset.x, origin.y + glyph.offset.y);
        let to_device = Affine::scale(run.size, run.size)
            .then(Affine::translate(x, y))
            .then(transform);
        if !to_device.is_finite() {
            continue;
        }
        if let Some(found) = run.font.image(glyph.id, device_size) {
            draw(GlyphPlacement::Image {
                image: found.image,
                transform: found.transform.then(to_device),
            });
        } else if let Some(path) = run.font.outline(glyph.id) {
            let transform = if device_size <= MAX_SNAPPED_SIZE {
                snap(to_device)
            } else {
                to_device
            };
            draw(GlyphPlacement::Outline { path, transform });
        }
    }
}

/// Rounds the position to steps that allow reusing masks. Across the line, whole
/// pixels also keep the baseline equally sharp on every line of text.
fn snap(transform: Affine) -> Affine {
    let Affine { a, b, c, d, e, f } = transform;
    let whole = f32::round;
    let part = |v: f32| (v * SUBPIXEL_STEPS).round() / SUBPIXEL_STEPS;
    let (e, f) = if b == 0.0 && c == 0.0 {
        (part(e), whole(f)) // horizontal text
    } else if a == 0.0 && d == 0.0 {
        (whole(e), part(f)) // a quarter turn
    } else {
        (part(e), part(f))
    };
    Affine { e, f, ..transform }
}

/// Glyphs with an image keep their colors, but a translucent color still makes
/// them translucent.
pub fn image_alpha(paint: &Paint) -> f32 {
    match paint.shader {
        Shader::Solid(color) => color.premultiplied()[3] * paint.alpha,
        _ => paint.alpha,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baselines_land_on_whole_pixels() {
        let upright = snap(Affine::new(16.0, 0.0, 0.0, 16.0, 10.3, 20.6));
        assert_eq!((upright.e, upright.f), (10.25, 21.0));
        let turned = snap(Affine::new(0.0, 16.0, -16.0, 0.0, 10.3, 20.6));
        assert_eq!((turned.e, turned.f), (10.0, 20.5));
        let slanted = snap(Affine::new(16.0, 1.0, 0.0, 16.0, 10.3, 20.6));
        assert_eq!((slanted.e, slanted.f), (10.25, 20.5));
    }
}
