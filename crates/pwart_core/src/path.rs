use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::{Point, RRect, Rect};

/// Which areas count as inside when a path overlaps itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FillRule {
    /// Inside when the contours wind around the point at all, counting opposite
    /// directions against each other.
    #[default]
    NonZero,
    /// Inside when a ray from the point crosses an odd number of edges.
    EvenOdd,
}

/// One step of a path. Every contour starts with a `MoveTo`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathElement {
    /// Begins a contour.
    MoveTo(Point),
    /// A straight line to a point.
    LineTo(Point),
    /// Control point, then end point.
    QuadTo(Point, Point),
    /// Two control points, then end point.
    CubicTo(Point, Point, Point),
    /// A straight line to where the contour began, with a join instead of two ends.
    Close,
}

/// Immutable path. Cloning is cheap and shares the elements.
///
/// Two paths are equal only if one is a clone of the other.
#[derive(Clone)]
pub struct Path {
    inner: Arc<Inner>,
}

struct Inner {
    id: u64,
    elements: Vec<PathElement>,
    fill_rule: FillRule,
    is_finite: bool,
    bounds: Rect,
}

impl Path {
    /// The outline of a rect with round corners, clockwise.
    pub fn from_rrect(rrect: &RRect) -> Self {
        let mut builder = PathBuilder::new();
        builder.add_rrect(rrect);
        builder.finish(FillRule::NonZero)
    }

    /// Unique for the lifetime of the process, shared by clones.
    pub fn id(&self) -> u64 {
        self.inner.id
    }

    /// What it consists of, with every curve as it was given.
    pub fn elements(&self) -> &[PathElement] {
        &self.inner.elements
    }

    /// The rule from [`PathBuilder::finish`].
    pub fn fill_rule(&self) -> FillRule {
        self.inner.fill_rule
    }

    /// True when no coordinate is NaN or infinite.
    pub fn is_finite(&self) -> bool {
        self.inner.is_finite
    }

    /// Contains all points, including control points, so it can be larger than what
    /// is drawn. Meaningless if the path is not finite.
    pub fn bounds(&self) -> Rect {
        self.inner.bounds
    }

    /// True when there is nothing but `MoveTo` and `Close`.
    pub fn is_empty(&self) -> bool {
        let is_segment =
            |e: &PathElement| !matches!(e, PathElement::MoveTo(_) | PathElement::Close);
        !self.elements().iter().any(is_segment)
    }
}

impl PartialEq for Path {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl fmt::Debug for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Path#{}({} elements)", self.id(), self.elements().len())
    }
}

/// Builds a [`Path`] step by step.
///
/// Drawing without a current point, right at the start, begins a contour at the
/// first point given. After `close`, the next contour begins where the closed one
/// did. Both are what the HTML canvas does.
#[derive(Clone, Debug, Default)]
pub struct PathBuilder {
    elements: Vec<PathElement>,
    /// Start of the current contour.
    start: Point,
    /// A contour is open, so segments can be added right away.
    is_open: bool,
}

impl PathBuilder {
    /// Nothing yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Begins a new contour.
    pub fn move_to(&mut self, p: Point) -> &mut Self {
        self.elements.push(PathElement::MoveTo(p));
        self.start = p;
        self.is_open = true;
        self
    }

    /// Adds a straight line.
    pub fn line_to(&mut self, p: Point) -> &mut Self {
        self.ensure_open(p);
        self.elements.push(PathElement::LineTo(p));
        self
    }

    /// Adds a quadratic curve that bends towards `control`.
    pub fn quad_to(&mut self, control: Point, p: Point) -> &mut Self {
        self.ensure_open(control);
        self.elements.push(PathElement::QuadTo(control, p));
        self
    }

    /// Adds a cubic curve that leaves towards `control1` and arrives from `control2`.
    pub fn cubic_to(&mut self, control1: Point, control2: Point, p: Point) -> &mut Self {
        self.ensure_open(control1);
        self.elements
            .push(PathElement::CubicTo(control1, control2, p));
        self
    }

    /// Adds a line to where the contour began.
    pub fn close(&mut self) -> &mut Self {
        if self.is_open {
            self.elements.push(PathElement::Close);
            self.is_open = false;
        }
        self
    }

    /// Adds a closed contour, clockwise on screen.
    pub fn add_rect(&mut self, rect: Rect) -> &mut Self {
        let [first, rest @ ..] = rect.corners();
        self.move_to(first);
        for corner in rest {
            self.line_to(corner);
        }
        self.close()
    }

    /// Adds a closed contour, clockwise on screen. Each corner is one cubic,
    /// which is off by at most 0.03% of the radius.
    pub fn add_rrect(&mut self, rrect: &RRect) -> &mut Self {
        /// Distance of the control points that best imitates a quarter circle.
        const KAPPA: f32 = 0.552_284_8;

        let RRect { rect, radii } = rrect.normalized();
        if rrect.is_rect() {
            return self.add_rect(rect);
        }
        let [tl, tr, br, bl] = radii;
        let p = Point::new;
        // How far the control points are from the corner.
        let k = 1.0 - KAPPA;
        let Rect {
            left,
            top,
            right,
            bottom,
        } = rect;
        self.move_to(p(left + tl.x, top))
            .line_to(p(right - tr.x, top))
            .cubic_to(
                p(right - tr.x * k, top),
                p(right, top + tr.y * k),
                p(right, top + tr.y),
            )
            .line_to(p(right, bottom - br.y))
            .cubic_to(
                p(right, bottom - br.y * k),
                p(right - br.x * k, bottom),
                p(right - br.x, bottom),
            )
            .line_to(p(left + bl.x, bottom))
            .cubic_to(
                p(left + bl.x * k, bottom),
                p(left, bottom - bl.y * k),
                p(left, bottom - bl.y),
            )
            .line_to(p(left, top + tl.y))
            .cubic_to(
                p(left, top + tl.y * k),
                p(left + tl.x * k, top),
                p(left + tl.x, top),
            )
            .close()
    }

    /// The rule only matters where the path overlaps itself.
    pub fn finish(self, fill_rule: FillRule) -> Path {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);

        let mut is_finite = true;
        let mut bounds: Option<Rect> = None;
        let mut add = |p: Point| {
            is_finite &= p.is_finite();
            let point = Rect::from_ltrb(p.x, p.y, p.x, p.y);
            bounds = Some(bounds.map_or(point, |b| b.union(point)));
        };
        for element in &self.elements {
            match *element {
                PathElement::MoveTo(a) | PathElement::LineTo(a) => add(a),
                PathElement::QuadTo(a, b) => [a, b].into_iter().for_each(&mut add),
                PathElement::CubicTo(a, b, c) => [a, b, c].into_iter().for_each(&mut add),
                PathElement::Close => {}
            }
        }
        Path {
            inner: Arc::new(Inner {
                id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                elements: self.elements,
                fill_rule,
                is_finite,
                bounds: bounds.unwrap_or_default(),
            }),
        }
    }

    fn ensure_open(&mut self, first: Point) {
        if !self.is_open {
            let start = if self.elements.is_empty() {
                first
            } else {
                self.start
            };
            self.move_to(start);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PathElement::{Close, LineTo, MoveTo};

    const A: Point = Point::new(1.0, 2.0);
    const B: Point = Point::new(3.0, 4.0);
    const C: Point = Point::new(5.0, 6.0);

    fn build(f: impl FnOnce(&mut PathBuilder)) -> Path {
        let mut builder = PathBuilder::new();
        f(&mut builder);
        builder.finish(FillRule::NonZero)
    }

    #[test]
    fn a_missing_move_starts_at_the_first_point() {
        let path = build(|b| {
            b.line_to(A).line_to(B);
        });
        assert_eq!(path.elements(), [MoveTo(A), LineTo(A), LineTo(B)]);
    }

    #[test]
    fn drawing_after_close_starts_where_the_contour_did() {
        let path = build(|b| {
            b.move_to(A).line_to(B).close().close().line_to(C);
        });
        let expected = [MoveTo(A), LineTo(B), Close, MoveTo(A), LineTo(C)];
        assert_eq!(path.elements(), expected);
    }

    #[test]
    fn bounds_contain_control_points() {
        let path = build(|b| {
            b.move_to(B).quad_to(C, A);
        });
        assert_eq!(path.bounds(), Rect::from_ltrb(1.0, 2.0, 5.0, 6.0));
    }

    #[test]
    fn empty_and_finite_are_detected() {
        let only_moves = build(|b| {
            b.move_to(A).close().move_to(B);
        });
        assert!(only_moves.is_empty());
        let nan = build(|b| {
            b.move_to(A).quad_to(Point::new(f32::NAN, 0.0), B);
        });
        assert!(!nan.is_finite() && !nan.is_empty());
    }
}
