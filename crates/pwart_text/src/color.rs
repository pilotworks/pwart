//! Glyphs made of several colors, from the `COLR` table. Each one becomes a small
//! picture, so it stays sharp at any size, and renderers need to know nothing about it.

use harfrust::{
    GlyphId,
    font::glyph::color::{Brush, ColorStop as FontStop, CompositeMode, Extend, PaintSink},
};
use pwart_core::{
    Affine, BlendMode, Canvas, Color, ColorStop, FillRule, LayerPaint, Paint, Path, PathBuilder,
    Picture, Point, Rect, Shader, TileMode,
};

use read_fonts::types::{BoundingBox, Matrix};

use crate::face::draw_outline;

/// Stands for the color of the text instead of an entry of the palette.
const FOREGROUND: u16 = 0xffff;

/// How often a gradient repeats around a circle, at most. Finer ones are only noise.
const MAX_SWEEPS: i32 = 200;

/// In em units, like everything about glyphs. `None` if the font has no colors for it, or
/// if they are broken.
pub(crate) fn read(
    font: &harfrust::Font,
    palette: u32,
    glyph: u32,
    foreground: Color,
) -> Option<Picture> {
    let glyph = font.color_glyphs().get(GlyphId::new(glyph))?;
    let palettes = font.palettes();
    let palette = palettes.get(palette).or_else(|| palettes.get(0));
    let colors = palette.map_or(&[][..], |palette| palette.colors());
    let mut canvas = Canvas::new();
    // From font units, where y points up.
    let scale = 1.0 / f32::from(font.units_per_em());
    canvas.concat(Affine::scale(scale, -scale));
    let mut sink = Sink {
        font,
        palette: colors
            .iter()
            .map(|c| Color::from_rgba8(c.red, c.green, c.blue, c.alpha))
            .collect(),
        foreground,
        canvas,
        transform: Affine::IDENTITY,
        transforms: Vec::new(),
        clip: None,
        clips: Vec::new(),
    };
    glyph.paint(&mut sink).ok()?;
    Some(sink.canvas.finish())
}

struct Sink<'a> {
    font: &'a harfrust::Font,
    palette: Vec<Color>,
    foreground: Color,
    canvas: Canvas,
    /// To font units, from whatever is being drawn with now.
    transform: Affine,
    transforms: Vec<Affine>,
    /// Contains everything that the clips let through, in font units. `None` if there are
    /// no clips yet.
    clip: Option<Rect>,
    clips: Vec<Option<Rect>>,
}

impl Sink<'_> {
    fn color(&self, index: u16, alpha: f32) -> Color {
        let color = match index {
            FOREGROUND => self.foreground,
            // Fonts may refer to colors that do not exist.
            index => *self
                .palette
                .get(usize::from(index))
                .unwrap_or(&Color::BLACK),
        };
        Color {
            a: color.a * alpha,
            ..color
        }
    }

    fn stops(&self, stops: &[FontStop]) -> Vec<ColorStop> {
        let stop = |s: &FontStop| ColorStop::new(s.offset, self.color(s.palette_index, s.alpha));
        stops.iter().map(stop).collect()
    }

    fn paint(&self, brush: &Brush<'_>) -> Paint {
        let point = |p: &read_fonts::types::Point<f32>| Point::new(p.x, p.y);
        Paint::new(match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => Shader::Solid(self.color(*palette_index, *alpha)),
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => Shader::LinearGradient {
                start: point(p0),
                end: point(p1),
                stops: self.stops(color_stops).into(),
                tile: tile(*extend),
            },
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => Shader::TwoCircleGradient {
                start_center: point(c0),
                start_radius: *r0,
                end_center: point(c1),
                end_radius: *r1,
                stops: self.stops(color_stops).into(),
                tile: tile(*extend),
            },
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => {
                let stops = self.stops(color_stops);
                let around = sweep(&stops, [*start_angle, *end_angle], *extend);
                // Those angles are clockwise for the reader, but our gradient goes the
                // other way round here, because y points up.
                let reversed = around.iter().rev();
                Shader::ConicGradient {
                    center: point(c0),
                    start_angle: 0.0,
                    stops: reversed
                        .map(|stop| ColorStop::new(1.0 - stop.offset, stop.color))
                        .collect(),
                }
            }
        })
    }

    fn outline(&self, glyph: GlyphId) -> Option<Path> {
        let mut builder = PathBuilder::new();
        draw_outline(self.font, glyph, Affine::IDENTITY, &mut builder)?;
        Some(builder.finish(FillRule::NonZero))
    }

    fn push_clip(&mut self, bounds: Rect) {
        self.clips.push(self.clip);
        let bounds = self.transform.map_rect_bounds(bounds);
        self.clip = Some(self.clip.map_or(bounds, |clip| clip.intersection(bounds)));
    }
}

impl PaintSink for Sink<'_> {
    fn push_transform(&mut self, transform: Matrix<f32>) {
        let inner = affine(&transform);
        self.canvas.save();
        self.canvas.concat(inner);
        self.transforms.push(self.transform);
        self.transform = inner.then(self.transform);
    }

    fn pop_transform(&mut self) {
        if let Some(transform) = self.transforms.pop() {
            self.transform = transform;
            self.canvas.restore();
        }
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let path = self.outline(glyph);
        self.canvas.save();
        match path {
            Some(path) => {
                self.canvas.clip_path(&path);
                self.push_clip(path.bounds());
            }
            // A shape without any area lets nothing through.
            None => {
                self.canvas.clip_rect(Rect::default());
                self.push_clip(Rect::default());
            }
        }
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
        let rect = Rect::from_ltrb(
            clip_box.x_min,
            clip_box.y_min,
            clip_box.x_max,
            clip_box.y_max,
        );
        self.canvas.save();
        self.canvas.clip_rect(rect);
        self.push_clip(rect);
    }

    fn pop_clip(&mut self) {
        if let Some(clip) = self.clips.pop() {
            self.clip = clip;
            self.canvas.restore();
        }
    }

    fn fill(&mut self, brush: Brush<'_>) {
        // Everything that is visible, in the units of the brush.
        let (Some(clip), Some(inverse)) = (self.clip, self.transform.inverse()) else {
            return;
        };
        let area = inverse.map_rect_bounds(clip);
        let margin = 0.01 * area.width().max(area.height());
        let paint = self.paint(&brush);
        self.canvas.draw_rect(area.outset(margin, margin), &paint);
    }

    /// Without a clip, if possible. Clips cost more, and most glyphs need none.
    fn fill_glyph(
        &mut self,
        glyph: GlyphId,
        brush_transform: Option<Matrix<f32>>,
        brush: Brush<'_>,
    ) {
        let is_solid = matches!(brush, Brush::Solid { .. });
        if let Some(transform) = brush_transform.filter(|_| !is_solid) {
            self.push_clip_glyph(glyph);
            self.push_transform(transform);
            self.fill(brush);
            self.pop_transform();
            self.pop_clip();
        } else if let Some(path) = self.outline(glyph) {
            let paint = self.paint(&brush);
            self.canvas.draw_path(&path, &paint);
        }
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        let layer = LayerPaint::new().with_blend(blend_mode(mode));
        self.canvas.save_layer(None, &layer);
    }

    fn pop_layer(&mut self) {
        self.canvas.restore();
    }
}

fn affine(m: &Matrix<f32>) -> Affine {
    Affine::new(m.xx, m.yx, m.xy, m.yy, m.dx, m.dy)
}

fn tile(extend: Extend) -> TileMode {
    match extend {
        Extend::Repeat => TileMode::Repeat,
        Extend::Reflect => TileMode::Mirror,
        _ => TileMode::Clamp,
    }
}

fn blend_mode(mode: CompositeMode) -> BlendMode {
    match mode {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Src => BlendMode::Src,
        CompositeMode::Dest => BlendMode::Dst,
        CompositeMode::DestOver => BlendMode::DstOver,
        CompositeMode::SrcIn => BlendMode::SrcIn,
        CompositeMode::DestIn => BlendMode::DstIn,
        CompositeMode::SrcOut => BlendMode::SrcOut,
        CompositeMode::DestOut => BlendMode::DstOut,
        CompositeMode::SrcAtop => BlendMode::SrcAtop,
        CompositeMode::DestAtop => BlendMode::DstAtop,
        CompositeMode::Xor => BlendMode::Xor,
        CompositeMode::Plus => BlendMode::Plus,
        CompositeMode::Screen => BlendMode::Screen,
        CompositeMode::Overlay => BlendMode::Overlay,
        CompositeMode::Darken => BlendMode::Darken,
        CompositeMode::Lighten => BlendMode::Lighten,
        CompositeMode::ColorDodge => BlendMode::ColorDodge,
        CompositeMode::ColorBurn => BlendMode::ColorBurn,
        CompositeMode::HardLight => BlendMode::HardLight,
        CompositeMode::SoftLight => BlendMode::SoftLight,
        CompositeMode::Difference => BlendMode::Difference,
        CompositeMode::Exclusion => BlendMode::Exclusion,
        CompositeMode::Multiply => BlendMode::Multiply,
        CompositeMode::HslHue => BlendMode::Hue,
        CompositeMode::HslSaturation => BlendMode::Saturation,
        CompositeMode::HslColor => BlendMode::Color,
        CompositeMode::HslLuminosity => BlendMode::Luminosity,
        _ => BlendMode::SrcOver,
    }
}

/// Turns a gradient between two angles in degrees into one that goes around exactly once,
/// from 0 to 360, which is all that is ever visible.
fn sweep(stops: &[ColorStop], [start, end]: [f32; 2], extend: Extend) -> Vec<ColorStop> {
    let (Some(first), Some(last)) = (stops.first(), stops.last()) else {
        return Vec::new();
    };
    let sector = end - start;
    let turn = |angle: f32| angle / 360.0;
    let mut all = Vec::new();
    if tile(extend) == TileMode::Clamp || sector <= 0.0 {
        all.push(ColorStop::new(turn(start).min(0.0), first.color));
        let place = |s: &ColorStop| ColorStop::new(turn(start + sector * s.offset), s.color);
        all.extend(stops.iter().map(place));
        all.push(ColorStop::new(turn(end).max(1.0), last.color));
    } else {
        // Casts saturate.
        let from = (-start / sector).floor() as i32;
        let to = ((360.0 - start) / sector).ceil() as i32;
        for index in from..to.min(from.saturating_add(MAX_SWEEPS)) {
            let begin = start + sector * index as f32;
            let is_reversed = extend == Extend::Reflect && index.rem_euclid(2) == 1;
            let place = |s: &ColorStop| {
                let offset = if is_reversed {
                    1.0 - s.offset
                } else {
                    s.offset
                };
                ColorStop::new(turn(begin + sector * offset), s.color)
            };
            if is_reversed {
                all.extend(stops.iter().rev().map(place));
            } else {
                all.extend(stops.iter().map(place));
            }
        }
    }
    cut(&all)
}

/// Only what is between 0 and 1, with the right colors at both ends.
fn cut(stops: &[ColorStop]) -> Vec<ColorStop> {
    let mut result: Vec<ColorStop> = Vec::new();
    let mut previous: Option<ColorStop> = None;
    for stop in stops {
        if let Some(before) = previous {
            for edge in [0.0, 1.0] {
                if before.offset < edge && stop.offset > edge {
                    let t = (edge - before.offset) / (stop.offset - before.offset);
                    result.push(ColorStop::new(edge, mix(before.color, stop.color, t)));
                }
            }
        }
        if (0.0..=1.0).contains(&stop.offset) {
            result.push(*stop);
        }
        previous = Some(*stop);
    }
    result
}

/// Like a gradient does it: with premultiplied colors.
fn mix(a: Color, b: Color, t: f32) -> Color {
    let (p, q) = (a.premultiplied(), b.premultiplied());
    let [red, green, blue, alpha] = [0, 1, 2, 3].map(|i| p[i] + (q[i] - p[i]) * t);
    if alpha <= 0.0 {
        return Color { a: 0.0, ..a };
    }
    Color::new(red / alpha, green / alpha, blue / alpha, alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offsets(range: [f32; 2], extend: Extend) -> Vec<(f32, f32)> {
        let gray = |v: f32| Color::new(v, v, v, 1.0);
        let stops = [
            ColorStop::new(0.0, gray(0.0)),
            ColorStop::new(1.0, gray(1.0)),
        ];
        let round = |v: f32| (v * 1000.0).round() / 1000.0;
        let around = sweep(&stops, range, extend);
        let pairs = around.iter().map(|s| (round(s.offset), round(s.color.r)));
        let mut pairs: Vec<_> = pairs.collect();
        pairs.dedup();
        pairs
    }

    #[test]
    fn sweeps_are_continued_all_around() {
        let pad = offsets([90.0, 180.0], Extend::Pad);
        assert_eq!(pad, [(0.0, 0.0), (0.25, 0.0), (0.5, 1.0), (1.0, 1.0)]);
        let repeat = offsets([90.0, 270.0], Extend::Repeat);
        let expected = [
            (0.0, 0.5),
            (0.25, 1.0),
            (0.25, 0.0),
            (0.75, 1.0),
            (0.75, 0.0),
            (1.0, 0.5),
        ];
        assert_eq!(repeat, expected);
        let reflect = offsets([90.0, 270.0], Extend::Reflect);
        assert_eq!(reflect, [(0.0, 0.5), (0.25, 0.0), (0.75, 1.0), (1.0, 0.5)]);
    }

    #[test]
    fn angles_outside_of_the_circle_are_cut_off() {
        let wide = offsets([-90.0, 450.0], Extend::Pad);
        assert_eq!(wide, [(0.0, 0.167), (1.0, 0.833)]);
        assert!(offsets([0.0, 1e-20], Extend::Repeat).len() <= 2 * MAX_SWEEPS as usize);
    }
}
