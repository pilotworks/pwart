use crate::{Point, Rect};

/// Radii of one elliptical corner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Radius {
    pub x: f32,
    pub y: f32,
}

impl Radius {
    /// A square corner.
    pub const ZERO: Self = Self::new(0.0, 0.0);

    /// An elliptical corner.
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// The same along x and y.
    pub const fn circular(r: f32) -> Self {
        Self::new(r, r)
    }
}

/// Rect with rounded corners.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RRect {
    pub rect: Rect,
    /// Top-left, top-right, bottom-right, bottom-left, as in CSS.
    pub radii: [Radius; 4],
}

impl RRect {
    /// Radii in the order top left, top right, bottom right, bottom left.
    pub const fn new(rect: Rect, radii: [Radius; 4]) -> Self {
        Self { rect, radii }
    }

    /// The same circular radius on every corner.
    pub const fn uniform(rect: Rect, radius: f32) -> Self {
        Self::new(rect, [Radius::circular(radius); 4])
    }

    /// A circle, as a square with corners that meet.
    pub const fn circle(center: Point, radius: f32) -> Self {
        let Point { x, y } = center;
        let rect = Rect::from_ltrb(x - radius, y - radius, x + radius, y + radius);
        Self::uniform(rect, radius)
    }

    /// The largest ellipse in a rect.
    pub const fn ellipse(rect: Rect) -> Self {
        let radius = Radius::new(
            0.5 * (rect.right - rect.left),
            0.5 * (rect.bottom - rect.top),
        );
        Self::new(rect, [radius; 4])
    }

    /// False if any number is NaN or infinite.
    pub fn is_finite(&self) -> bool {
        self.rect.is_finite()
            && self
                .radii
                .iter()
                .all(|r| r.x.is_finite() && r.y.is_finite())
    }

    /// True when every corner is square.
    pub fn is_rect(&self) -> bool {
        self.radii.iter().all(|r| r.x <= 0.0 || r.y <= 0.0)
    }

    /// Makes the radii fit, by the rules of CSS Backgrounds 3, section 4.5.
    ///
    /// Corners with a radius that is not positive become square. If the radii
    /// along any side add up to more than its length, all radii shrink by the
    /// same factor, so the corners keep their shape.
    pub fn normalized(&self) -> Self {
        let mut radii = self.radii.map(|r| {
            if r.x > 0.0 && r.y > 0.0 {
                r
            } else {
                Radius::ZERO
            }
        });
        let [tl, tr, br, bl] = radii;
        let (width, height) = (self.rect.width(), self.rect.height());
        let factor = [
            (width, tl.x, tr.x),
            (width, bl.x, br.x),
            (height, tl.y, bl.y),
            (height, tr.y, br.y),
        ]
        .into_iter()
        .map(|(side, a, b)| f64::from(side) / (f64::from(a) + f64::from(b)))
        // Two square corners give infinity, or NaN on an empty side.
        .filter(|f| *f < 1.0)
        .fold(1.0, f64::min);
        if factor < 1.0 {
            for r in &mut radii {
                r.x = (f64::from(r.x) * factor) as f32;
                r.y = (f64::from(r.y) * factor) as f32;
            }
        }
        Self::new(self.rect, radii)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECT: Rect = Rect::from_ltrb(0.0, 0.0, 100.0, 40.0);

    #[test]
    fn radii_that_fit_are_unchanged() {
        let rrect = RRect::uniform(RECT, 20.0);
        assert_eq!(rrect.normalized(), rrect);
    }

    #[test]
    fn one_overfull_side_shrinks_every_radius() {
        let radii = [
            Radius::circular(40.0),
            Radius::circular(10.0),
            Radius::circular(10.0),
            Radius::circular(40.0),
        ];
        // The left side holds 80 in 40, so everything is halved.
        let expected = [20.0, 5.0, 5.0, 20.0].map(Radius::circular);
        assert_eq!(RRect::new(RECT, radii).normalized().radii, expected);
    }

    #[test]
    fn opposite_corners_may_overlap() {
        let square = Rect::from_ltrb(0.0, 0.0, 100.0, 100.0);
        let big = Radius::circular(80.0);
        let radii = [big, Radius::ZERO, big, Radius::ZERO];
        assert_eq!(RRect::new(square, radii).normalized().radii, radii);
    }

    #[test]
    fn half_zero_and_negative_radii_are_square() {
        let radii = [
            Radius::new(5.0, 0.0),
            Radius::new(-1.0, 5.0),
            Radius::ZERO,
            Radius::circular(4.0),
        ];
        let rrect = RRect::new(RECT, radii).normalized();
        assert_eq!(rrect.radii[..3], [Radius::ZERO; 3]);
        assert_eq!(rrect.radii[3], Radius::circular(4.0));
        assert!(!rrect.is_rect());
    }
}
