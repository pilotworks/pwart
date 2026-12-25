use crate::{Point, Rect};

/// 2D affine transform with the same layout as CSS `matrix(a, b, c, d, e, f)`:
///
/// ```text
/// x' = a*x + c*y + e
/// y' = b*x + d*y + f
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Default for Affine {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Affine {
    /// Changes nothing.
    pub const IDENTITY: Self = Self::new(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);

    /// In the order of CSS `matrix()`.
    pub const fn new(a: f32, b: f32, c: f32, d: f32, e: f32, f: f32) -> Self {
        Self { a, b, c, d, e, f }
    }

    /// Moves by this much.
    pub const fn translate(x: f32, y: f32) -> Self {
        Self::new(1.0, 0.0, 0.0, 1.0, x, y)
    }

    /// Enlarges away from the origin. Negative numbers mirror.
    pub const fn scale(x: f32, y: f32) -> Self {
        Self::new(x, 0.0, 0.0, y, 0.0, 0.0)
    }

    /// Positive angles turn clockwise on screen, because y points down.
    pub fn rotate(radians: f32) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self::new(cos, sin, -sin, cos, 0.0, 0.0)
    }

    /// Slants by the given tangents: `x' = x + kx*y`, `y' = y + ky*x`.
    pub const fn skew(kx: f32, ky: f32) -> Self {
        Self::new(1.0, ky, kx, 1.0, 0.0, 0.0)
    }

    /// Applies `self` first, then `next`.
    pub fn then(self, next: Self) -> Self {
        Self {
            a: next.a * self.a + next.c * self.b,
            b: next.b * self.a + next.d * self.b,
            c: next.a * self.c + next.c * self.d,
            d: next.b * self.c + next.d * self.d,
            e: next.a * self.e + next.c * self.f + next.e,
            f: next.b * self.e + next.d * self.f + next.f,
        }
    }

    /// False if any number is NaN or infinite.
    pub fn is_finite(self) -> bool {
        [self.a, self.b, self.c, self.d, self.e, self.f]
            .iter()
            .all(|v| v.is_finite())
    }

    /// Computed in `f64`, because `f32` products easily underflow to zero.
    pub fn determinant(self) -> f64 {
        f64::from(self.a) * f64::from(self.d) - f64::from(self.b) * f64::from(self.c)
    }

    /// Where a point ends up.
    pub fn map_point(self, p: Point) -> Point {
        Point::new(
            self.a * p.x + self.c * p.y + self.e,
            self.b * p.x + self.d * p.y + self.f,
        )
    }

    /// Bounding box of the transformed rect.
    pub fn map_rect_bounds(self, rect: Rect) -> Rect {
        let [first, rest @ ..] = rect.corners().map(|p| self.map_point(p));
        let start = Rect::from_ltrb(first.x, first.y, first.x, first.y);
        rest.iter()
            .fold(start, |r, p| r.union(Rect::from_ltrb(p.x, p.y, p.x, p.y)))
    }

    /// True when axis-aligned rects stay axis-aligned: any mix of scaling,
    /// mirroring, moving and quarter turns.
    pub fn keeps_axis_alignment(self) -> bool {
        (self.b == 0.0 && self.c == 0.0) || (self.a == 0.0 && self.d == 0.0)
    }

    /// `None` when nothing can be drawn with this transform: it is singular, not
    /// finite, or so extreme that its inverse does not fit in `f32`.
    pub fn inverse(self) -> Option<Self> {
        let det = self.determinant();
        if !self.is_finite() || det == 0.0 {
            return None;
        }
        let [a, b, c, d, e, f] = [self.a, self.b, self.c, self.d, self.e, self.f].map(f64::from);
        let inverse = Self {
            a: (d / det) as f32,
            b: (-b / det) as f32,
            c: (-c / det) as f32,
            d: (a / det) as f32,
            e: ((c * f - d * e) / det) as f32,
            f: ((b * e - a * f) / det) as f32,
        };
        let [x, y] = inverse.row_lengths();
        (inverse.is_finite() && x.is_normal() && y.is_normal()).then_some(inverse)
    }

    /// Lengths of `(a, c)` and `(b, d)`.
    ///
    /// For the inverse of a drawing transform, this is how far local x and local
    /// y change per device pixel, moving perpendicular to a vertical or
    /// horizontal local edge. Dividing a local distance to such an edge by it
    /// gives the distance in device pixels, whatever the scale or skew.
    pub fn row_lengths(self) -> [f32; 2] {
        [self.a.hypot(self.c), self.b.hypot(self.d)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    fn assert_near(a: Point, b: Point) {
        assert!(
            (a.x - b.x).abs() < 1e-4 && (a.y - b.y).abs() < 1e-4,
            "{a:?} != {b:?}"
        );
    }

    #[test]
    fn then_applies_left_operand_first() {
        let p = Point::new(1.0, 2.0);
        let t = Affine::scale(10.0, 10.0).then(Affine::translate(5.0, 0.0));
        assert_near(t.map_point(p), Point::new(15.0, 20.0));
        let t = Affine::translate(5.0, 0.0).then(Affine::scale(10.0, 10.0));
        assert_near(t.map_point(p), Point::new(60.0, 20.0));
    }

    #[test]
    fn then_matches_mapping_twice() {
        let first = Affine::new(1.5, 0.3, -0.7, 2.0, 4.0, -9.0);
        let next = Affine::new(0.2, -1.1, 0.9, 0.4, 7.0, 3.0);
        let p = Point::new(3.0, -5.0);
        assert_near(
            first.then(next).map_point(p),
            next.map_point(first.map_point(p)),
        );
    }

    #[test]
    fn rotation_is_clockwise_on_screen() {
        let p = Affine::rotate(FRAC_PI_2).map_point(Point::new(1.0, 0.0));
        assert_near(p, Point::new(0.0, 1.0));
    }

    #[test]
    fn rotated_bounds_contain_all_corners() {
        let r = Rect::from_ltrb(0.0, 0.0, 10.0, 20.0);
        let b = Affine::rotate(FRAC_PI_2).map_rect_bounds(r);
        assert_near(Point::new(b.left, b.top), Point::new(-20.0, 0.0));
        assert_near(Point::new(b.right, b.bottom), Point::new(0.0, 10.0));
    }

    #[test]
    fn inverse_undoes_the_transform() {
        let t = Affine::new(1.5, 0.3, -0.7, 2.0, 4.0, -9.0);
        let p = Point::new(3.0, -5.0);
        assert_near(t.inverse().unwrap().map_point(t.map_point(p)), p);
    }

    #[test]
    fn inverse_row_lengths_are_local_units_per_pixel() {
        let t = Affine::scale(4.0, 0.5).then(Affine::rotate(0.7));
        let [x, y] = t.inverse().unwrap().row_lengths();
        assert!((x - 0.25).abs() < 1e-5 && (y - 2.0).abs() < 1e-5);
    }

    #[test]
    fn unusable_transforms_have_no_inverse() {
        for t in [
            Affine::scale(0.0, 1.0),
            Affine::new(1.0, 2.0, 2.0, 4.0, 0.0, 0.0),
            Affine::translate(f32::NAN, 0.0),
            Affine::scale(f32::INFINITY, 1.0),
            Affine::scale(1e-39, 1e-39),
        ] {
            assert_eq!(t.inverse(), None, "{t:?}");
        }
    }

    #[test]
    fn axis_alignment_survives_quarter_turns_only() {
        assert!(Affine::scale(-2.0, 3.0).keeps_axis_alignment());
        assert!(Affine::new(0.0, 1.0, -1.0, 0.0, 5.0, 5.0).keeps_axis_alignment());
        assert!(!Affine::rotate(0.1).keeps_axis_alignment());
        assert!(!Affine::skew(0.1, 0.0).keeps_axis_alignment());
    }
}
