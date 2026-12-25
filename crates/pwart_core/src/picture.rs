use std::sync::Arc;

use crate::{Affine, GlyphRun, LayerPaint, Paint, Path, Point, RRect, Rect, Stroke};

/// Index into [`Picture::paints`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaintId(pub u32);

/// Index into [`Picture::rrects`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RRectId(pub u32);

/// Index into [`Picture::paths`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathId(pub u32);

/// Index into [`Picture::glyph_runs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlyphRunId(pub u32);

/// Index into [`Picture::strokes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StrokeId(pub u32);

/// One recorded command. Shapes that are drawn are finite and not empty.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Op {
    Save,
    /// Like `Save`, but everything until the matching `Restore` is drawn on its
    /// own first, and then put down as a whole.
    ///
    /// Clips and transforms from outside apply to the finished layer and to the
    /// content, respectively. Content outside of `bounds`, rounded out to whole
    /// device pixels, is cut off.
    SaveLayer {
        bounds: Option<Rect>,
        paint: LayerPaint,
    },
    /// Ends a `Save` or a `SaveLayer`.
    Restore,
    /// Applied inside the current transform.
    Concat(Affine),
    /// Limits drawing to the inside of a rect. An empty rect hides everything.
    ClipRect(Rect),
    ClipRRect(RRectId),
    ClipPath(PathId),
    DrawRect {
        rect: Rect,
        paint: PaintId,
    },
    DrawRRect {
        rrect: RRectId,
        paint: PaintId,
    },
    DrawPath {
        path: PathId,
        /// `None` fills the path.
        stroke: Option<StrokeId>,
        paint: PaintId,
    },
    /// Glyphs with an image are drawn as they are and only use the alpha and blend
    /// mode of the paint.
    DrawGlyphs {
        run: GlyphRunId,
        origin: Point,
        /// In local units, not in those of the font.
        stroke: Option<StrokeId>,
        paint: PaintId,
    },
    /// The area inside `outer` but not inside `inner`.
    DrawDRRect {
        outer: RRectId,
        inner: RRectId,
        paint: PaintId,
    },
}

/// Immutable display list. Cloning is cheap.
#[derive(Clone, Debug)]
pub struct Picture {
    inner: Arc<Inner>,
}

#[derive(Debug)]
pub(crate) struct Inner {
    pub cull_rect: Rect,
    pub ops: Vec<Op>,
    pub paints: Vec<Paint>,
    pub rrects: Vec<RRect>,
    pub paths: Vec<Path>,
    pub glyph_runs: Vec<GlyphRun>,
    pub strokes: Vec<Stroke>,
}

impl Picture {
    pub(crate) fn new(inner: Inner) -> Self {
        Self {
            inner: Arc::new(inner),
        }
    }

    /// The area the recording was made for. A hint, not a clip.
    pub fn cull_rect(&self) -> Rect {
        self.inner.cull_rect
    }

    /// Commands in drawing order. Every `Save` and `SaveLayer` has a matching
    /// `Restore`.
    pub fn ops(&self) -> &[Op] {
        &self.inner.ops
    }

    /// Gradients have at least two sorted stops, images a source of whole pixels
    /// inside the image, and alpha is in `0..=1`. The style is always `Fill`: strokes
    /// are part of the commands.
    pub fn paints(&self) -> &[Paint] {
        &self.inner.paints
    }

    /// With a positive finite width, a miter limit of at least 1, and usable dashes.
    pub fn strokes(&self) -> &[Stroke] {
        &self.inner.strokes
    }

    /// Not empty, with a positive finite size. Single offsets may still be NaN.
    pub fn glyph_runs(&self) -> &[GlyphRun] {
        &self.inner.glyph_runs
    }

    /// Finite and not empty.
    pub fn paths(&self) -> &[Path] {
        &self.inner.paths
    }

    /// Finite, not empty, and with radii that fit.
    pub fn rrects(&self) -> &[RRect] {
        &self.inner.rrects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_is_send_and_sync() {
        fn check<T: Send + Sync>() {}
        check::<Picture>();
    }
}
