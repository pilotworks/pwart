//! From boxes with a position to commands on a canvas. This is the only part of the
//! program that draws.

use std::rc::Rc;

use pwart::{
    BoxShadow, Canvas, Color, FillRule, LayerPaint, Paint, PathBuilder, Point, RRect, Radius, Rect,
    Sampling, Shader, Stroke, text::macos_smoothing,
};

use crate::{
    layout::{Fragment, PlacedMarker},
    style::{Gradient, Shadow, Sides, Style},
    text::Word,
};

/// Draws a page. Returns the color for everything around it.
pub fn page(canvas: &mut Canvas, root: &Fragment, scale: f32, size: (f32, f32)) -> Color {
    // The background of `<html>`, or else of `<body>`, is for the whole window.
    let has_background = |f: &&Fragment| f.style.background.a > 0.0 || f.style.gradient.is_some();
    let body = root.children.first().map(|(_, body)| &**body);
    let source = Some(root)
        .filter(has_background)
        .or(body.filter(has_background));
    let mut painter = Painter {
        canvas,
        scale,
        without_background: source.map(|f| f.style.clone()),
    };
    if let Some(gradient) = source.and_then(|f| f.style.gradient.as_ref()) {
        let rect = Rect::from_xywh(0.0, 0.0, size.0, size.1);
        let paint = Paint::new(shader(gradient, rect));
        painter.canvas.draw_rect(rect, &paint);
    }
    painter.fragment(root, Point::new(0.0, 0.0));
    source.map_or(Color::WHITE, |f| f.style.background)
}

struct Painter<'c> {
    canvas: &'c mut Canvas,
    /// Device pixels per layout pixel.
    scale: f32,
    /// Whose background has been drawn already.
    without_background: Option<Rc<Style>>,
}

impl Painter<'_> {
    fn fragment(&mut self, fragment: &Fragment, at: Point) {
        let style = &fragment.style;
        if style.opacity == 0.0 {
            return;
        }
        let has_layer = style.opacity < 1.0;
        if has_layer {
            // As a whole, or the parts would shine through each other.
            let layer = LayerPaint::new().with_alpha(style.opacity);
            self.canvas.save_layer(None, &layer);
        }
        let rect = Rect::from_xywh(at.x, at.y, fragment.width, fragment.height);
        self.decorations(style, rect);
        if style.clips {
            self.canvas.save();
            let inside = self.padding_box(style, rect);
            self.canvas.clip_rrect(&inside);
        }
        if let Some((place, image)) = &fragment.image {
            let place = self.snap(place.translated(at.x, at.y));
            let paint = Paint::solid(Color::BLACK);
            let bounds = image.bounds();
            let inside = self.padding_box(style, rect);
            self.canvas.with_save(|canvas| {
                if !inside.is_rect() {
                    canvas.clip_rrect(&inside);
                }
                canvas.draw_image(image, bounds, place, Sampling::Linear, &paint);
            });
        }
        match &fragment.marker {
            Some(PlacedMarker::Disc(disc)) => {
                let disc = RRect::ellipse(self.snap(disc.translated(at.x, at.y)));
                self.canvas.draw_rrect(&disc, &Paint::solid(style.color));
            }
            Some(PlacedMarker::Circle(disc)) => {
                let outside = RRect::ellipse(self.snap(disc.translated(at.x, at.y)));
                let inside =
                    RRect::ellipse(outside.rect.outset(-1.0 / self.scale, -1.0 / self.scale));
                self.canvas
                    .draw_drrect(&outside, &inside, &Paint::solid(style.color));
            }
            Some(PlacedMarker::Number(position, word)) => {
                let position = Point::new(position.x + at.x, position.y + at.y);
                self.word(word, position, style.color);
            }
            None => {}
        }
        for (position, child) in &fragment.children {
            self.fragment(child, Point::new(at.x + position.x, at.y + position.y));
        }
        if let Some((origin, lines)) = &fragment.lines {
            let (x, y) = (at.x + origin.x, at.y + origin.y);
            for (rect, style) in &lines.spans {
                self.decorations(style, rect.translated(x, y));
            }
            for (rect, style) in &lines.decorations {
                let rect = self.snap(rect.translated(x, y));
                self.canvas.draw_rect(rect, &Paint::solid(style.color));
            }
            for (position, word, style) in &lines.words {
                let position = Point::new(position.x + x, position.y + y);
                self.word(word, position, style.color);
            }
            for (position, child) in &lines.boxes {
                self.fragment(child, Point::new(position.x + x, position.y + y));
            }
        }
        if style.clips {
            self.canvas.restore();
        }
        if has_layer {
            self.canvas.restore();
        }
    }

    fn word(&mut self, word: &Word, mut at: Point, color: Color) {
        // Blurry in one direction is enough: baselines are on whole pixels.
        at.y = (at.y * self.scale).round() / self.scale;
        // As thick as in the browsers of the system.
        let size = word.pieces.first().map_or(0.0, |piece| piece.run.size);
        let mut paint = Paint::solid(color);
        if cfg!(target_os = "macos") && size > 0.0 {
            let width = macos_smoothing(size * self.scale, color) / self.scale;
            paint = paint.with_stroke(Stroke::new(width).with_fill());
        }
        for piece in &word.pieces {
            self.canvas.draw_glyphs(&piece.run, at, &paint);
            at.x += piece.advance;
        }
    }

    /// Edges on whole device pixels are sharp, and neighbors leave no gap.
    fn snap(&self, rect: Rect) -> Rect {
        let snap = |v: f32| (v * self.scale).round() / self.scale;
        Rect::from_ltrb(
            snap(rect.left),
            snap(rect.top),
            snap(rect.right),
            snap(rect.bottom),
        )
    }

    /// Without the border, but with the padding.
    fn padding_box(&self, style: &Style, rect: Rect) -> RRect {
        inner(&border_box(style, self.snap(rect)), style.border_width)
    }

    /// Shadows, background and border of a box.
    fn decorations(&mut self, style: &Rc<Style>, rect: Rect) {
        let shape = border_box(style, self.snap(rect));
        let shadow = |shadow: &Shadow| BoxShadow {
            offset: shadow.offset,
            blur_sigma: shadow.blur / 2.0,
            spread: shadow.spread,
            color: shadow.color.unwrap_or(style.color),
            inset: shadow.is_inset,
        };
        // The first shadow is on top.
        for outer in style.shadows.iter().rev().filter(|s| !s.is_inset) {
            self.canvas.draw_box_shadow(&shape, &shadow(outer));
        }
        let is_drawn = self.without_background.as_ref();
        if !is_drawn.is_some_and(|drawn| Rc::ptr_eq(drawn, style)) {
            if style.background.a > 0.0 {
                self.canvas
                    .draw_rrect(&shape, &Paint::solid(style.background));
            }
            if let Some(gradient) = &style.gradient {
                let paint = Paint::new(shader(gradient, shape.rect));
                self.canvas.draw_rrect(&shape, &paint);
            }
        }
        let inside = inner(&shape, style.border_width);
        for inset in style.shadows.iter().rev().filter(|s| s.is_inset) {
            self.canvas.draw_box_shadow(&inside, &shadow(inset));
        }
        self.border(style, &shape, &inside);
    }

    fn border(&mut self, style: &Style, outside: &RRect, inside: &RRect) {
        let Sides {
            top,
            right,
            bottom,
            left,
        } = style.border_width;
        if top + right + bottom + left == 0.0 {
            return;
        }
        let colors = style.border_color.map(|c| c.unwrap_or(style.color));
        let color = [
            (top, colors.top),
            (right, colors.right),
            (bottom, colors.bottom),
            (left, colors.left),
        ];
        // Sides without a width do not matter.
        let visible: Vec<Color> = color.iter().filter(|c| c.0 > 0.0).map(|c| c.1).collect();
        if visible.iter().all(|color| *color == visible[0]) {
            let paint = Paint::solid(visible[0]);
            self.canvas.draw_drrect(outside, inside, &paint);
            return;
        }
        // Each side is the part of the ring between two diagonals through the corners.
        let (outer, inner) = (outside.rect.corners(), inside.rect.corners());
        for (index, (width, color)) in color.into_iter().enumerate() {
            if width == 0.0 {
                continue;
            }
            let next = (index + 1) % 4;
            let mut path = PathBuilder::new();
            path.move_to(outer[index])
                .line_to(outer[next])
                .line_to(inner[next])
                .line_to(inner[index])
                .close();
            let path = path.finish(FillRule::NonZero);
            self.canvas.with_save(|canvas| {
                canvas.clip_path(&path);
                canvas.draw_drrect(outside, inside, &Paint::solid(color));
            });
        }
    }
}

fn border_box(style: &Style, rect: Rect) -> RRect {
    let radii = style.radii.map(|radius| {
        let resolve = |whole: f32| radius.resolve(Some(whole)).unwrap_or(0.0);
        Radius::new(resolve(rect.width()), resolve(rect.height()))
    });
    RRect::new(rect, radii).normalized()
}

/// The shape within a border. Its corners are sharper by as much as the border is wide.
fn inner(shape: &RRect, border: Sides<f32>) -> RRect {
    let rect = shape.rect;
    let (left, top) = (rect.left + border.left, rect.top + border.top);
    let right = (rect.right - border.right).max(left);
    let bottom = (rect.bottom - border.bottom).max(top);
    let [top_left, top_right, bottom_right, bottom_left] = shape.radii;
    let less = |radius: Radius, x: f32, y: f32| {
        Radius::new((radius.x - x).max(0.0), (radius.y - y).max(0.0))
    };
    RRect::new(
        Rect::from_ltrb(left, top, right, bottom),
        [
            less(top_left, border.left, border.top),
            less(top_right, border.right, border.top),
            less(bottom_right, border.right, border.bottom),
            less(bottom_left, border.left, border.bottom),
        ],
    )
}

/// In CSS, the line of a gradient is just long enough for the first and the last color to
/// be exactly in the corners.
fn shader(gradient: &Gradient, rect: Rect) -> Shader {
    let (sin, cos) = gradient.angle.sin_cos();
    let half = (rect.width() * sin.abs() + rect.height() * cos.abs()) / 2.0;
    let center = rect.center();
    let end = |half: f32| Point::new(center.x + sin * half, center.y - cos * half);
    Shader::linear_gradient(end(-half), end(half), &gradient.stops)
}
