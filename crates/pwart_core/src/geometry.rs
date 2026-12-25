/// A place, or a distance along x and y. Y points down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// False if a coordinate is NaN or infinite.
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}

/// Axis-aligned rectangle. Y points down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    /// From the positions of its edges.
    pub const fn from_ltrb(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// From its upper left corner and its size.
    pub const fn from_xywh(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self::from_ltrb(x, y, x + width, y + height)
    }

    /// True for zero or negative sizes, and when any edge is NaN.
    pub fn is_empty(self) -> bool {
        !(self.left < self.right && self.top < self.bottom)
    }

    /// Whether a point is inside. Points on the left and upper edge are, those on the others
    /// are not, so neighbors never share one.
    pub fn contains(self, p: Point) -> bool {
        (self.left..self.right).contains(&p.x) && (self.top..self.bottom).contains(&p.y)
    }

    pub fn center(self) -> Point {
        Point::new(
            0.5 * (self.left + self.right),
            0.5 * (self.top + self.bottom),
        )
    }

    /// The same rect at another place.
    #[must_use]
    pub fn translated(self, x: f32, y: f32) -> Self {
        Self::from_ltrb(self.left + x, self.top + y, self.right + x, self.bottom + y)
    }

    /// Negative if the edges are swapped.
    pub fn width(self) -> f32 {
        self.right - self.left
    }

    /// Negative if the edges are swapped.
    pub fn height(self) -> f32 {
        self.bottom - self.top
    }

    /// False if an edge is NaN or infinite.
    pub fn is_finite(self) -> bool {
        [self.left, self.top, self.right, self.bottom]
            .iter()
            .all(|v| v.is_finite())
    }

    /// True when the interiors overlap. Sharing only an edge does not count.
    pub fn intersects(self, other: Self) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }

    /// The common area. Empty when the rects do not intersect.
    pub fn intersection(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    /// Smallest rect containing both.
    pub fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// Moves the vertical edges out by `dx` and the horizontal edges by `dy`.
    pub fn outset(self, dx: f32, dy: f32) -> Self {
        Self {
            left: self.left - dx,
            top: self.top - dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
        }
    }

    /// The smallest rect with whole coordinates that contains this one.
    pub fn round_out(self) -> Self {
        Self {
            left: self.left.floor(),
            top: self.top.floor(),
            right: self.right.ceil(),
            bottom: self.bottom.ceil(),
        }
    }

    /// Top-left, top-right, bottom-right, bottom-left.
    pub fn corners(self) -> [Point; 4] {
        [
            Point::new(self.left, self.top),
            Point::new(self.right, self.top),
            Point::new(self.right, self.bottom),
            Point::new(self.left, self.bottom),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xywh_converts_to_edges() {
        assert_eq!(
            Rect::from_xywh(10.0, 20.0, 30.0, 40.0),
            Rect::from_ltrb(10.0, 20.0, 40.0, 60.0)
        );
    }

    #[test]
    fn empty_covers_inverted_and_nan() {
        assert!(!Rect::from_ltrb(0.0, 0.0, 1.0, 1.0).is_empty());
        assert!(Rect::from_ltrb(0.0, 0.0, 0.0, 1.0).is_empty());
        assert!(Rect::from_ltrb(2.0, 0.0, 1.0, 1.0).is_empty());
        assert!(Rect::from_ltrb(0.0, f32::NAN, 1.0, 1.0).is_empty());
    }

    #[test]
    fn touching_rects_do_not_intersect() {
        let a = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
        assert!(!a.intersects(Rect::from_ltrb(10.0, 0.0, 20.0, 10.0)));
        assert!(a.intersects(Rect::from_ltrb(9.0, 9.0, 20.0, 20.0)));
    }
}
