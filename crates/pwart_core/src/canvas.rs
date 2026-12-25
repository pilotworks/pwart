use crate::{
    Affine, BoxShadow, Color, FillRule, Filter, FiltersId, GlyphRun, GlyphRunId, Image, Join,
    LayerId, LayerPaint, Matrix4, MatrixId, Op, Paint, PaintId, PaintStyle, Path, PathBuilder,
    PathId, Picture, Point, PositionedGlyph, RRect, RRectId, Radius, Rect, Sampling, Shader,
    Stroke, StrokeId, TileMode, picture::Inner,
};

/// Records drawing commands into a [`Picture`]. Never draws anything itself.
#[derive(Debug, Default)]
pub struct Canvas {
    recording: Inner,
    /// The paint of the last command as it was passed in, to spot repeats.
    last_paint: Option<Paint>,
    /// Number of `save` and `save_layer` calls without a `restore` yet.
    depth: usize,
}

impl Canvas {
    /// Begins with an identity transform and no clips.
    pub fn new() -> Self {
        Self::default()
    }

    /// Ends the recording. Any `save` left open is closed.
    pub fn finish(mut self) -> Picture {
        while self.depth > 0 {
            self.restore();
        }
        Picture::new(self.recording)
    }

    /// Remembers the transform and the clips until the matching
    /// [`restore`](Self::restore).
    pub fn save(&mut self) {
        self.depth += 1;
        self.recording.ops.push(Op::Save);
    }

    /// Like [`save`](Self::save), but draws everything until the matching
    /// `restore` into a layer of its own, which is then put down as a whole.
    ///
    /// Needed for the opacity of a group: overlapping shapes inside do not show
    /// through each other. Also for blending a group with what is below it.
    ///
    /// Clips that are already active apply to the finished layer. Content outside
    /// of `bounds`, rounded out to whole device pixels, may be left out: it helps
    /// to keep layers small. An empty rect, or one that is not finite, hides the
    /// whole layer.
    pub fn save_layer(&mut self, bounds: Option<Rect>, layer: &LayerPaint) {
        let bounds = bounds.map(|rect| {
            let is_usable = rect.is_finite() && !rect.is_empty();
            if is_usable { rect } else { Rect::default() }
        });
        self.depth += 1;
        self.recording.layers.push(layer.canonical());
        let paint = LayerId((self.recording.layers.len() - 1) as u32);
        self.recording.ops.push(Op::SaveLayer { bounds, paint });
    }

    /// Like [`save_layer`](Self::save_layer), but turns the finished layer in space, inside
    /// of the current transform. What is drawn into it stays flat.
    ///
    /// `bounds` is required, because the layer needs a size of its own: as many pixels as it
    /// covers on screen where it is closest to the viewer. Content outside is cut off.
    /// Nothing is drawn for layers that are seen from the side or are behind the viewer. The
    /// back shows the content mirrored, see [`Matrix4::shows_front`].
    ///
    /// Layers do not cut through each other: later ones are on top, so draw those that are
    /// farther away first. To turn several layers together, combine their matrices.
    pub fn save_layer_3d(&mut self, bounds: Rect, matrix: &Matrix4, layer: &LayerPaint) {
        if bounds.is_empty() || !bounds.is_finite() {
            return self.save_layer(Some(Rect::default()), layer);
        }
        self.depth += 1;
        self.recording.layers.push(layer.canonical());
        self.recording.matrices.push(*matrix);
        self.recording.ops.push(Op::SaveLayer3d {
            bounds,
            matrix: MatrixId((self.recording.matrices.len() - 1) as u32),
            paint: LayerId((self.recording.layers.len() - 1) as u32),
        });
    }

    /// Undoes every state change since the matching `save`. Finishes the layer if
    /// it was a `save_layer`.
    pub fn restore(&mut self) {
        debug_assert!(self.depth > 0, "restore without a matching save");
        if self.depth > 0 {
            self.depth -= 1;
            self.recording.ops.push(Op::Restore);
        }
    }

    /// Runs `f` between `save` and `restore`.
    pub fn with_save(&mut self, f: impl FnOnce(&mut Self)) {
        self.save();
        self.run_and_restore(f);
    }

    /// Runs `f` between `save_layer` and `restore`.
    pub fn with_layer(
        &mut self,
        bounds: Option<Rect>,
        layer: &LayerPaint,
        f: impl FnOnce(&mut Self),
    ) {
        self.save_layer(bounds, layer);
        self.run_and_restore(f);
    }

    /// Runs `f` between `save_layer_3d` and `restore`.
    pub fn with_layer_3d(
        &mut self,
        bounds: Rect,
        matrix: &Matrix4,
        layer: &LayerPaint,
        f: impl FnOnce(&mut Self),
    ) {
        self.save_layer_3d(bounds, matrix, layer);
        self.run_and_restore(f);
    }

    fn run_and_restore(&mut self, f: impl FnOnce(&mut Self)) {
        let depth = self.depth;
        f(self);
        // Also closes any `save` that `f` left open.
        while self.depth >= depth {
            self.restore();
        }
    }

    /// Moves everything that is drawn next. See [`concat`](Self::concat).
    pub fn translate(&mut self, x: f32, y: f32) {
        self.concat(Affine::translate(x, y));
    }

    /// Enlarges everything that is drawn next, away from the origin.
    pub fn scale(&mut self, x: f32, y: f32) {
        self.concat(Affine::scale(x, y));
    }

    /// Turns everything that is drawn next around the origin, clockwise.
    pub fn rotate(&mut self, radians: f32) {
        self.concat(Affine::rotate(radians));
    }

    /// Applies `transform` inside the current one: it affects what is drawn
    /// next before all transforms that are already active.
    pub fn concat(&mut self, transform: Affine) {
        self.recording.ops.push(Op::Concat(transform));
    }

    /// Limits everything drawn until the matching `restore` to `rect`.
    ///
    /// An empty rect, or one that is not finite, hides everything.
    pub fn clip_rect(&mut self, rect: Rect) {
        let is_usable = rect.is_finite() && !rect.is_empty();
        let rect = if is_usable { rect } else { Rect::default() };
        self.recording.ops.push(Op::ClipRect(rect));
    }

    /// Like [`clip_rect`](Self::clip_rect), with rounded corners.
    pub fn clip_rrect(&mut self, rrect: &RRect) {
        if rrect.is_rect() || !rrect.is_finite() || rrect.rect.is_empty() {
            let is_usable = rrect.is_finite();
            return self.clip_rect(if is_usable {
                rrect.rect
            } else {
                Rect::default()
            });
        }
        let id = self.add_rrect(rrect);
        self.recording.ops.push(Op::ClipRRect(id));
    }

    /// Like [`clip_rect`](Self::clip_rect), for the inside of a path.
    pub fn clip_path(&mut self, path: &Path) {
        if path.is_empty() || !path.is_finite() {
            return self.clip_rect(Rect::default());
        }
        let id = self.add_path(path);
        self.recording.ops.push(Op::ClipPath(id));
    }

    /// Draws a rect. Nothing happens if it is empty or not finite.
    pub fn draw_rect(&mut self, rect: Rect, paint: &Paint) {
        if rect.is_empty() || !rect.is_finite() {
            return;
        }
        if let PaintStyle::Stroke(stroke) = &paint.style {
            return self.stroke_rrect(&RRect::uniform(rect, 0.0), stroke, paint);
        }
        if let Some(paint) = self.add_paint(paint) {
            self.recording.ops.push(Op::DrawRect { rect, paint });
        }
    }

    /// Draws a circle. Nothing happens if the radius is not positive.
    pub fn draw_circle(&mut self, center: Point, radius: f32, paint: &Paint) {
        self.draw_rrect(&RRect::circle(center, radius), paint);
    }

    /// Draws a rect with round corners. See [`RRect`] for what happens if they do not fit.
    pub fn draw_rrect(&mut self, rrect: &RRect, paint: &Paint) {
        if rrect.rect.is_empty() || !rrect.is_finite() {
            return;
        }
        if let PaintStyle::Stroke(stroke) = &paint.style {
            return self.stroke_rrect(&rrect.normalized(), stroke, paint);
        }
        if rrect.is_rect() {
            return self.draw_rect(rrect.rect, paint);
        }
        if let Some(paint) = self.add_paint(paint) {
            let rrect = self.add_rrect(rrect);
            self.recording.ops.push(Op::DrawRRect { rrect, paint });
        }
    }

    /// The result is a ring, which is much cheaper to draw than a path if it can
    /// be described by two rounded rects.
    fn stroke_rrect(&mut self, rrect: &RRect, stroke: &Stroke, paint: &Paint) {
        let filled = Paint {
            style: PaintStyle::Fill,
            ..paint.clone()
        };
        if stroke.is_fill_only() {
            return self.draw_rrect(rrect, &filled);
        }
        let half = stroke.width / 2.0;
        // The offset of an ellipse is not an ellipse, but that of a circle is a
        // circle. Square corners stay square if they are allowed to be pointed.
        let is_ring = rrect.radii.iter().all(|r| {
            let is_square = r.x <= 0.0;
            let stays_square = stroke.join == Join::Miter && stroke.miter_limit >= 1.5;
            r.x == r.y && (!is_square || stays_square)
        });
        if !is_ring || stroke.dash.is_some() || stroke.canonical().is_none() {
            return self.draw_path(&Path::from_rrect(rrect), paint);
        }
        let grown = |by: f32| {
            let radii = rrect.radii.map(|r| {
                let is_square = r.x <= 0.0;
                Radius::circular(if is_square { 0.0 } else { (r.x + by).max(0.0) })
            });
            RRect::new(rrect.rect.outset(by, by), radii)
        };
        if stroke.fills {
            self.draw_rrect(&grown(half), &filled);
        } else {
            self.draw_drrect(&grown(half), &grown(-half), &filled);
        }
    }

    /// Draws the shadow of a box, but not the box. Nothing is drawn below the box
    /// itself, so it may be translucent. Shadows that are `inset` go on top of the
    /// background of the box instead, and are only visible inside.
    pub fn draw_box_shadow(&mut self, shape: &RRect, shadow: &BoxShadow) {
        if shape.rect.is_empty() || !shape.is_finite() || !shadow.is_finite() {
            return;
        }
        let paint = Paint::solid(shadow.color);
        let caster = shadow.caster(shape);
        if caster.rect.is_empty() || !caster.is_finite() {
            // Without a hole, no light falls into the box.
            if shadow.inset {
                self.draw_rrect(shape, &paint);
            }
            return;
        }
        if let Some(paint) = self.add_paint(&paint) {
            let caster = self.add_rrect(&caster);
            let shape = self.add_rrect(shape);
            self.recording.ops.push(Op::DrawBoxShadow {
                caster,
                shape,
                sigma: shadow.blur_sigma.max(0.0),
                is_inset: shadow.inset,
                paint,
            });
        }
    }

    /// Replaces everything drawn so far inside of `shape` by a filtered copy, for
    /// effects such as frosted glass. Draw the translucent glass on top afterwards.
    ///
    /// Only sees what is in the current layer. A blur treats the edges of the shape
    /// like mirrors, so colors from outside do not leak in.
    pub fn filter_backdrop(&mut self, shape: &RRect, filters: &[Filter]) {
        let filters: Vec<Filter> = filters.iter().filter_map(Filter::canonical).collect();
        if shape.rect.is_empty() || !shape.is_finite() || filters.is_empty() {
            return;
        }
        let shape = self.add_rrect(shape);
        self.recording.filters.push(filters);
        let filters = FiltersId((self.recording.filters.len() - 1) as u32);
        self.recording
            .ops
            .push(Op::FilterBackdrop { shape, filters });
    }

    /// Fills a path, or draws along it if the paint has a stroke. When filling,
    /// contours that are still open are closed with a line.
    ///
    /// Contours without any length have no direction. Round and square caps still
    /// draw a dot there, aligned with the axes.
    pub fn draw_path(&mut self, path: &Path, paint: &Paint) {
        if path.is_empty() || !path.is_finite() {
            return;
        }
        let Some(stroke) = self.add_stroke(&paint.style) else {
            return;
        };
        if let Some(paint) = self.add_paint(paint) {
            let path = self.add_path(path);
            self.recording.ops.push(Op::DrawPath {
                path,
                stroke,
                paint,
            });
        }
    }

    /// Draws glyphs that are already laid out. `origin` is where the baseline
    /// starts.
    ///
    /// Positions are rounded a little so that glyphs can be reused: along the
    /// line to a quarter of a device pixel, and across to a whole one.
    pub fn draw_glyphs(&mut self, run: &GlyphRun, origin: Point, paint: &Paint) {
        let is_usable = run.size.is_finite() && run.size > 0.0 && origin.is_finite();
        if !is_usable || run.glyphs.is_empty() {
            return;
        }
        // Without a single color, there is none to give to such glyphs.
        let (foreground, alpha) = match paint.shader {
            Shader::Solid(color) => (Color { a: 1.0, ..color }, color.a),
            _ => (Color::BLACK, 1.0),
        };
        let picture = |glyph: &PositionedGlyph| run.font.picture(glyph.id, foreground);
        if !run.glyphs.iter().any(|glyph| picture(glyph).is_some()) {
            return self.draw_run(run, origin, paint);
        }
        let mut plain = Vec::new();
        for glyph in run.glyphs.iter() {
            let Some(picture) = picture(glyph) else {
                plain.push(*glyph);
                continue;
            };
            // Glyphs may overlap, so the order matters.
            self.draw_plain_glyphs(run, std::mem::take(&mut plain), origin, paint);
            let place = Affine::scale(run.size, run.size).then(Affine::translate(
                origin.x + glyph.offset.x,
                origin.y + glyph.offset.y,
            ));
            if !place.is_finite() {
                continue;
            }
            let layer = LayerPaint::new()
                .with_alpha(alpha * paint.alpha)
                .with_blend(paint.blend);
            if layer == LayerPaint::new() {
                self.draw_picture(&picture, place);
            } else {
                self.with_layer(None, &layer, |canvas| canvas.draw_picture(&picture, place));
            }
        }
        self.draw_plain_glyphs(run, plain, origin, paint);
    }

    /// Some of the glyphs of a run.
    fn draw_plain_glyphs(
        &mut self,
        run: &GlyphRun,
        glyphs: Vec<PositionedGlyph>,
        origin: Point,
        paint: &Paint,
    ) {
        if !glyphs.is_empty() {
            let run = GlyphRun {
                glyphs: glyphs.into(),
                ..run.clone()
            };
            self.draw_run(&run, origin, paint);
        }
    }

    fn draw_run(&mut self, run: &GlyphRun, origin: Point, paint: &Paint) {
        let Some(stroke) = self.add_stroke(&paint.style) else {
            return;
        };
        if let Some(paint) = self.add_paint(paint) {
            if self.recording.glyph_runs.last() != Some(run) {
                self.recording.glyph_runs.push(run.clone());
            }
            let run = GlyphRunId((self.recording.glyph_runs.len() - 1) as u32);
            self.recording.ops.push(Op::DrawGlyphs {
                run,
                origin,
                stroke,
                paint,
            });
        }
    }

    /// Draws the area inside `outer` but not inside `inner`, such as a border.
    ///
    /// An empty `inner` leaves no hole.
    pub fn draw_drrect(&mut self, outer: &RRect, inner: &RRect, paint: &Paint) {
        if outer.rect.is_empty() || !outer.is_finite() || !inner.is_finite() {
            return;
        }
        if inner.rect.is_empty() {
            return self.draw_rrect(outer, paint);
        }
        if let PaintStyle::Stroke(_) = paint.style {
            let mut builder = PathBuilder::new();
            builder.add_rrect(outer).add_rrect(inner);
            return self.draw_path(&builder.finish(FillRule::EvenOdd), paint);
        }
        if let Some(paint) = self.add_paint(paint) {
            let outer = self.add_rrect(outer);
            let inner = self.add_rrect(inner);
            self.recording.ops.push(Op::DrawDRRect {
                outer,
                inner,
                paint,
            });
        }
    }

    /// Stretches the `src` part of an image, in pixels, over `dst`.
    ///
    /// Parts of `src` outside the image draw nothing. Pixels outside `src` never
    /// bleed in. Uses the alpha and blend mode of `paint`, but not its shader
    /// or style.
    pub fn draw_image(
        &mut self,
        image: &Image,
        src: Rect,
        dst: Rect,
        sampling: Sampling,
        paint: &Paint,
    ) {
        let is_usable = |r: Rect| r.is_finite() && !r.is_empty();
        if !is_usable(src) || !is_usable(dst) {
            return;
        }
        let transform = Affine::translate(-src.left, -src.top)
            .then(Affine::scale(
                dst.width() / src.width(),
                dst.height() / src.height(),
            ))
            .then(Affine::translate(dst.left, dst.top));
        let bounds = Rect::from_ltrb(0.0, 0.0, image.width() as f32, image.height() as f32);
        let visible = src.intersection(bounds);
        if visible.is_empty() {
            return;
        }
        let dst = if visible == src {
            dst
        } else {
            transform.map_rect_bounds(visible)
        };
        let shader = Shader::Image {
            image: image.clone(),
            source: visible,
            transform,
            tile_x: TileMode::Clamp,
            tile_y: TileMode::Clamp,
            sampling,
        };
        self.draw_rect(
            dst,
            &Paint {
                shader,
                style: PaintStyle::Fill,
                ..paint.clone()
            },
        );
    }

    /// Draws everything in another picture, with its own state: transforms and clips in
    /// it end with it. It becomes part of the current layer.
    ///
    /// The commands are copied, but not the paths, glyphs and images they use.
    pub fn draw_picture(&mut self, picture: &Picture, transform: Affine) {
        if picture.ops().is_empty() {
            return;
        }
        self.save();
        if transform != Affine::IDENTITY {
            self.concat(transform);
        }
        let to = &mut self.recording;
        let start = |length: usize| length as u32;
        let (paints, rrects) = (start(to.paints.len()), start(to.rrects.len()));
        let (paths, runs) = (start(to.paths.len()), start(to.glyph_runs.len()));
        let (strokes, layers) = (start(to.strokes.len()), start(to.layers.len()));
        let filters = start(to.filters.len());
        let matrices = start(to.matrices.len());
        to.paints.extend_from_slice(picture.paints());
        to.rrects.extend_from_slice(picture.rrects());
        to.paths.extend_from_slice(picture.paths());
        to.glyph_runs.extend_from_slice(picture.glyph_runs());
        to.strokes.extend_from_slice(picture.strokes());
        to.layers.extend_from_slice(picture.layers());
        to.filters.extend_from_slice(picture.filters());
        to.matrices.extend_from_slice(picture.matrices());
        // The same commands, with ids that count from the new places.
        let ops = picture.ops().iter().map(|op| {
            let mut op = *op;
            match &mut op {
                Op::Save | Op::Restore | Op::Concat(_) | Op::ClipRect(_) => {}
                Op::SaveLayer { paint, .. } => paint.0 += layers,
                Op::SaveLayer3d { matrix, paint, .. } => {
                    matrix.0 += matrices;
                    paint.0 += layers;
                }
                Op::ClipRRect(id) => id.0 += rrects,
                Op::ClipPath(id) => id.0 += paths,
                Op::DrawRect { paint, .. } => paint.0 += paints,
                Op::DrawRRect { rrect, paint } => {
                    rrect.0 += rrects;
                    paint.0 += paints;
                }
                Op::DrawDRRect {
                    outer,
                    inner,
                    paint,
                } => {
                    outer.0 += rrects;
                    inner.0 += rrects;
                    paint.0 += paints;
                }
                Op::DrawPath {
                    path,
                    stroke,
                    paint,
                } => {
                    path.0 += paths;
                    if let Some(stroke) = stroke {
                        stroke.0 += strokes;
                    }
                    paint.0 += paints;
                }
                Op::DrawGlyphs {
                    run, stroke, paint, ..
                } => {
                    run.0 += runs;
                    if let Some(stroke) = stroke {
                        stroke.0 += strokes;
                    }
                    paint.0 += paints;
                }
                Op::DrawBoxShadow {
                    caster,
                    shape,
                    paint,
                    ..
                } => {
                    caster.0 += rrects;
                    shape.0 += rrects;
                    paint.0 += paints;
                }
                Op::FilterBackdrop { shape, filters: id } => {
                    shape.0 += rrects;
                    id.0 += filters;
                }
            }
            op
        });
        to.ops.extend(ops);
        // It is no longer the last one in the table.
        self.last_paint = None;
        self.restore();
    }

    /// `None` when the paint draws nothing.
    fn add_paint(&mut self, paint: &Paint) -> Option<PaintId> {
        // Runs of the same paint are common; a full lookup is not worth it.
        if self.last_paint.as_ref() != Some(paint) {
            self.recording.paints.push(paint.canonical()?);
            self.last_paint = Some(paint.clone());
        }
        Some(PaintId((self.recording.paints.len() - 1) as u32))
    }

    /// `None` when nothing is drawn, `Some(None)` for fills.
    fn add_stroke(&mut self, style: &PaintStyle) -> Option<Option<StrokeId>> {
        let PaintStyle::Stroke(stroke) = style else {
            return Some(None);
        };
        if stroke.is_fill_only() {
            return Some(None);
        }
        let stroke = stroke.canonical()?;
        if self.recording.strokes.last() != Some(&stroke) {
            self.recording.strokes.push(stroke);
        }
        Some(Some(StrokeId((self.recording.strokes.len() - 1) as u32)))
    }

    fn add_path(&mut self, path: &Path) -> PathId {
        if self.recording.paths.last() != Some(path) {
            self.recording.paths.push(path.clone());
        }
        PathId((self.recording.paths.len() - 1) as u32)
    }

    fn add_rrect(&mut self, rrect: &RRect) -> RRectId {
        self.recording.rrects.push(rrect.normalized());
        RRectId((self.recording.rrects.len() - 1) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;

    const UNIT: Rect = Rect::from_ltrb(0.0, 0.0, 1.0, 1.0);

    #[test]
    fn finish_closes_open_saves() {
        let mut canvas = Canvas::new();
        canvas.save();
        canvas.save();
        let ops = canvas.finish().ops().to_vec();
        assert_eq!(ops, [Op::Save, Op::Save, Op::Restore, Op::Restore]);
    }

    #[test]
    fn with_save_closes_saves_left_open_inside() {
        let mut canvas = Canvas::new();
        canvas.save();
        canvas.with_save(|c| c.save());
        assert_eq!(canvas.depth, 1);
    }

    #[test]
    fn with_save_survives_extra_restores_inside() {
        let mut canvas = Canvas::new();
        canvas.with_save(|c| c.restore());
        assert_eq!(canvas.finish().ops(), [Op::Save, Op::Restore]);
    }

    #[test]
    #[cfg_attr(debug_assertions, should_panic(expected = "without a matching save"))]
    fn extra_restore_is_ignored_in_release() {
        let mut canvas = Canvas::new();
        canvas.restore();
        assert!(canvas.finish().ops().is_empty());
    }

    #[test]
    fn bad_rects_are_not_recorded() {
        let mut canvas = Canvas::new();
        let paint = Paint::solid(Color::BLACK);
        canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 0.0, 5.0), &paint);
        canvas.draw_rect(Rect::from_ltrb(5.0, 0.0, 1.0, 5.0), &paint);
        canvas.draw_rect(Rect::from_ltrb(f32::NAN, 0.0, 1.0, 5.0), &paint);
        canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, f32::INFINITY, 5.0), &paint);
        assert!(canvas.finish().ops().is_empty());
    }

    #[test]
    fn repeated_paints_are_shared() {
        let mut canvas = Canvas::new();
        canvas.draw_rect(UNIT, &Paint::solid(Color::BLACK));
        canvas.draw_rect(UNIT, &Paint::solid(Color::BLACK));
        canvas.draw_rect(UNIT, &Paint::solid(Color::WHITE));
        assert_eq!(canvas.finish().paints().len(), 2);
    }

    #[test]
    fn square_rrects_are_recorded_as_rects() {
        let mut canvas = Canvas::new();
        let square = RRect::uniform(UNIT, 0.0);
        canvas.clip_rrect(&square);
        canvas.draw_rrect(&square, &Paint::solid(Color::BLACK));
        let picture = canvas.finish();
        assert!(matches!(
            picture.ops(),
            [Op::ClipRect(_), Op::DrawRect { .. }]
        ));
        assert!(picture.rrects().is_empty());
    }

    #[test]
    fn unusable_clips_hide_everything() {
        let bad = Rect::from_ltrb(0.0, f32::NAN, 1.0, 1.0);
        let inverted = Rect::from_ltrb(5.0, 0.0, 1.0, 1.0);
        let mut canvas = Canvas::new();
        canvas.clip_rect(bad);
        canvas.clip_rrect(&RRect::uniform(bad, 1.0));
        canvas.clip_rrect(&RRect::uniform(inverted, 1.0));
        for op in canvas.finish().ops() {
            assert!(matches!(op, Op::ClipRect(r) if r.is_empty()), "{op:?}");
        }
    }

    #[test]
    fn image_parts_outside_the_source_shrink_the_destination() {
        let image = Image::from_rgba8(4, 4, vec![0; 64], crate::AlphaType::Premultiplied).unwrap();
        let mut canvas = Canvas::new();
        canvas.draw_image(
            &image,
            Rect::from_ltrb(-4.0, 0.0, 4.0, 4.0),
            Rect::from_ltrb(0.0, 0.0, 80.0, 40.0),
            Sampling::Linear,
            &Paint::solid(Color::BLACK),
        );
        let picture = canvas.finish();
        let [Op::DrawRect { rect, .. }] = picture.ops() else {
            panic!("expected one rect");
        };
        assert_eq!(*rect, Rect::from_ltrb(40.0, 0.0, 80.0, 40.0));
    }

    #[test]
    fn strokes_can_fill_as_well() {
        let ops = |rrect: RRect, stroke: Stroke| {
            let mut canvas = Canvas::new();
            let paint = Paint::solid(Color::BLACK).with_stroke(stroke.with_fill());
            canvas.draw_rrect(&rrect, &paint);
            canvas.draw_path(&Path::from_rrect(&rrect), &paint);
            canvas.finish()
        };
        let rect = Rect::from_ltrb(10.0, 10.0, 50.0, 30.0);
        let round = RRect::uniform(rect, 6.0);
        let picture = ops(round, Stroke::new(4.0));
        let [
            Op::DrawRRect { .. },
            Op::DrawPath {
                stroke: Some(_), ..
            },
        ] = picture.ops()
        else {
            panic!("{:?}", picture.ops());
        };
        assert_eq!(
            picture.rrects()[0],
            RRect::uniform(rect.outset(2.0, 2.0), 8.0)
        );
        // Nothing but the inside is left.
        for width in [0.0, -1.0] {
            let picture = ops(round, Stroke::new(width));
            let [Op::DrawRRect { .. }, Op::DrawPath { stroke: None, .. }] = picture.ops() else {
                panic!("{:?}", picture.ops());
            };
            assert_eq!(picture.rrects(), [round]);
        }
        assert!(ops(round, Stroke::new(f32::NAN)).ops().is_empty());
    }

    #[test]
    fn strokes_of_simple_boxes_become_rings() {
        let rect = Rect::from_ltrb(10.0, 10.0, 50.0, 30.0);
        let paint = |stroke| Paint::solid(Color::BLACK).with_stroke(stroke);
        let ops = |rrect: RRect, stroke| {
            let mut canvas = Canvas::new();
            canvas.draw_rrect(&rrect, &paint(stroke));
            canvas.finish()
        };
        let sharp = RRect::uniform(rect, 0.0);
        let round = RRect::uniform(rect, 6.0);
        let picture = ops(round, Stroke::new(4.0));
        assert!(matches!(picture.ops(), [Op::DrawDRRect { .. }]));
        assert_eq!(
            picture.rrects()[0],
            RRect::uniform(rect.outset(2.0, 2.0), 8.0)
        );
        assert_eq!(
            picture.rrects()[1],
            RRect::uniform(rect.outset(-2.0, -2.0), 4.0)
        );
        // Wider than the box: no hole is left.
        let picture = ops(sharp, Stroke::new(25.0));
        assert!(matches!(picture.ops(), [Op::DrawRect { .. }]));
        // These need the real thing.
        let oval = RRect::new(rect, [Radius::new(9.0, 3.0); 4]);
        for (rrect, stroke) in [
            (sharp, Stroke::new(4.0).with_join(Join::Round)),
            (round, Stroke::new(4.0).with_dash(&[3.0], 0.0)),
            (oval, Stroke::new(4.0)),
        ] {
            let picture = ops(rrect, stroke);
            assert!(matches!(
                picture.ops(),
                [Op::DrawPath {
                    stroke: Some(_),
                    ..
                }]
            ));
        }
        assert!(ops(sharp, Stroke::new(0.0)).ops().is_empty());
    }
}
