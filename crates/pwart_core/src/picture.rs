use std::sync::Arc;

use crate::{Affine, Paint, Rect};

/// Index into [`Picture::paints`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaintId(pub u32);

/// One recorded command.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Op {
    Save,
    Restore,
    /// Applied inside the current transform.
    Concat(Affine),
    /// The rect is finite and not empty.
    DrawRect {
        rect: Rect,
        paint: PaintId,
    },
}

/// Immutable display list. Cloning is cheap.
#[derive(Clone, Debug)]
pub struct Picture {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    cull_rect: Rect,
    ops: Vec<Op>,
    paints: Vec<Paint>,
}

impl Picture {
    pub(crate) fn new(cull_rect: Rect, ops: Vec<Op>, paints: Vec<Paint>) -> Self {
        Self {
            inner: Arc::new(Inner {
                cull_rect,
                ops,
                paints,
            }),
        }
    }

    /// The area the recording was made for. A hint, not a clip.
    pub fn cull_rect(&self) -> Rect {
        self.inner.cull_rect
    }

    /// Commands in drawing order. Every `Save` has a matching `Restore`.
    pub fn ops(&self) -> &[Op] {
        &self.inner.ops
    }

    pub fn paints(&self) -> &[Paint] {
        &self.inner.paints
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
