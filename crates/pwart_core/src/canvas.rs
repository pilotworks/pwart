use crate::{Affine, Op, Paint, PaintId, Picture, Rect};

/// Records drawing commands into a [`Picture`]. Never draws anything itself.
#[derive(Debug)]
pub struct Canvas {
    cull_rect: Rect,
    ops: Vec<Op>,
    paints: Vec<Paint>,
    /// Number of `save` calls without a `restore` yet.
    depth: usize,
}

impl Canvas {
    pub fn new(cull_rect: Rect) -> Self {
        Self {
            cull_rect,
            ops: Vec::new(),
            paints: Vec::new(),
            depth: 0,
        }
    }

    /// Ends the recording. Any `save` left open is closed.
    pub fn finish(mut self) -> Picture {
        while self.depth > 0 {
            self.restore();
        }
        Picture::new(self.cull_rect, self.ops, self.paints)
    }

    pub fn save(&mut self) {
        self.depth += 1;
        self.ops.push(Op::Save);
    }

    /// Undoes every state change since the matching `save`.
    pub fn restore(&mut self) {
        debug_assert!(self.depth > 0, "restore without a matching save");
        if self.depth > 0 {
            self.depth -= 1;
            self.ops.push(Op::Restore);
        }
    }

    /// Runs `f` between `save` and `restore`.
    pub fn with_save(&mut self, f: impl FnOnce(&mut Self)) {
        self.save();
        let depth = self.depth;
        f(self);
        // Also closes any `save` that `f` left open.
        while self.depth >= depth {
            self.restore();
        }
    }

    /// Applies `transform` inside the current one: it affects what is drawn
    /// next before all transforms that are already active.
    pub fn concat(&mut self, transform: Affine) {
        self.ops.push(Op::Concat(transform));
    }

    pub fn draw_rect(&mut self, rect: Rect, paint: &Paint) {
        if rect.is_empty() || !rect.is_finite() {
            return;
        }
        let paint = self.add_paint(paint);
        self.ops.push(Op::DrawRect { rect, paint });
    }

    fn add_paint(&mut self, paint: &Paint) -> PaintId {
        // Runs of the same paint are common; a full lookup is not worth it.
        if self.paints.last() != Some(paint) {
            self.paints.push(*paint);
        }
        PaintId((self.paints.len() - 1) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;

    const UNIT: Rect = Rect::from_ltrb(0.0, 0.0, 1.0, 1.0);

    #[test]
    fn finish_closes_open_saves() {
        let mut canvas = Canvas::new(UNIT);
        canvas.save();
        canvas.save();
        let ops = canvas.finish().ops().to_vec();
        assert_eq!(ops, [Op::Save, Op::Save, Op::Restore, Op::Restore]);
    }

    #[test]
    fn with_save_closes_saves_left_open_inside() {
        let mut canvas = Canvas::new(UNIT);
        canvas.save();
        canvas.with_save(|c| c.save());
        assert_eq!(canvas.depth, 1);
    }

    #[test]
    fn with_save_survives_extra_restores_inside() {
        let mut canvas = Canvas::new(UNIT);
        canvas.with_save(|c| c.restore());
        assert_eq!(canvas.finish().ops(), [Op::Save, Op::Restore]);
    }

    #[test]
    #[cfg_attr(debug_assertions, should_panic(expected = "without a matching save"))]
    fn extra_restore_is_ignored_in_release() {
        let mut canvas = Canvas::new(UNIT);
        canvas.restore();
        assert!(canvas.finish().ops().is_empty());
    }

    #[test]
    fn bad_rects_are_not_recorded() {
        let mut canvas = Canvas::new(UNIT);
        let paint = Paint::fill(Color::BLACK);
        canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 0.0, 5.0), &paint);
        canvas.draw_rect(Rect::from_ltrb(5.0, 0.0, 1.0, 5.0), &paint);
        canvas.draw_rect(Rect::from_ltrb(f32::NAN, 0.0, 1.0, 5.0), &paint);
        canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, f32::INFINITY, 5.0), &paint);
        assert!(canvas.finish().ops().is_empty());
    }

    #[test]
    fn repeated_paints_are_shared() {
        let mut canvas = Canvas::new(UNIT);
        canvas.draw_rect(UNIT, &Paint::fill(Color::BLACK));
        canvas.draw_rect(UNIT, &Paint::fill(Color::BLACK));
        canvas.draw_rect(UNIT, &Paint::fill(Color::WHITE));
        assert_eq!(canvas.finish().paints().len(), 2);
    }
}
