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
    pub const IDENTITY: Self = Self::new(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);

    pub const fn new(a: f32, b: f32, c: f32, d: f32, e: f32, f: f32) -> Self {
        Self { a, b, c, d, e, f }
    }

    pub const fn translate(x: f32, y: f32) -> Self {
        Self::new(1.0, 0.0, 0.0, 1.0, x, y)
    }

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

    pub fn is_finite(self) -> bool {
        [self.a, self.b, self.c, self.d, self.e, self.f]
            .iter()
            .all(|v| v.is_finite())
    }

    /// Computed in `f64`, because `f32` products easily underflow to zero.
    pub fn determinant(self) -> f64 {
        f64::from(self.a) * f64::from(self.d) - f64::from(self.b) * f64::from(self.c)
    }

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

    /// How far local x and local y change per device pixel, moving
    /// perpendicular to the local axis' edges: the length of each row of the
    /// inverse matrix.
    ///
    /// Dividing a local distance to a vertical or horizontal edge by this gives
    /// the distance in device pixels, whatever the scale or skew.
    ///
    /// `None` when the transform cannot be drawn with: not finite or singular.
    pub fn local_units_per_pixel(self) -> Option<[f32; 2]> {
        let det = self.determinant().abs();
        if !self.is_finite() || det == 0.0 {
            return None;
        }
        let x = f64::from(self.c).hypot(f64::from(self.d)) / det;
        let y = f64::from(self.a).hypot(f64::from(self.b)) / det;
        let units = [x as f32, y as f32];
        units
            .iter()
            .all(|v| v.is_finite() && *v > 0.0)
            .then_some(units)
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
    fn units_per_pixel_inverts_scale_and_ignores_rotation() {
        let t = Affine::scale(4.0, 0.5).then(Affine::rotate(0.7));
        let [x, y] = t.local_units_per_pixel().unwrap();
        assert!((x - 0.25).abs() < 1e-5 && (y - 2.0).abs() < 1e-5);
    }

    #[test]
    fn unusable_transforms_have_no_units_per_pixel() {
        for t in [
            Affine::scale(0.0, 1.0),
            Affine::new(1.0, 2.0, 2.0, 4.0, 0.0, 0.0),
            Affine::translate(f32::NAN, 0.0),
            Affine::scale(f32::INFINITY, 1.0),
        ] {
            assert_eq!(t.local_units_per_pixel(), None, "{t:?}");
        }
    }
}
