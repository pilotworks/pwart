use crate::{Color, Point, RRect, Radius};

/// Changes a finished layer before it is put down, or the backdrop.
///
/// Works on sRGB values, like the filter functions of CSS. Those are available as
/// constructors, with formulas from Filter Effects Level 1
/// (<https://drafts.csswg.org/filter-effects-1/>).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Filter {
    /// Gaussian blur with this standard deviation, in local units.
    Blur(f32),
    /// Puts a blurred copy in a single color behind the content.
    DropShadow(DropShadow),
    /// Four rows for red, green, blue and alpha of the result. Each one has the
    /// factors for red, green, blue and alpha of the source, and a number to add.
    /// Colors are not premultiplied. Results are limited to `0..=1`.
    ColorMatrix([f32; 20]),
}

/// Shadow behind whatever is in a layer, following its shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropShadow {
    /// In local units, like the blur.
    pub offset: Point,
    /// Standard deviation, in local units.
    pub blur_sigma: f32,
    pub color: Color,
}

impl DropShadow {
    /// `blur_sigma` is the standard deviation, as in CSS `drop-shadow()`.
    pub const fn new(offset: Point, blur_sigma: f32, color: Color) -> Self {
        Self {
            offset,
            blur_sigma,
            color,
        }
    }
}

impl Filter {
    /// 0 is black, 1 changes nothing.
    pub fn brightness(amount: f32) -> Self {
        Self::per_channel(amount, 0.0)
    }

    /// 0 is gray, 1 changes nothing.
    pub fn contrast(amount: f32) -> Self {
        Self::per_channel(amount, 0.5 - 0.5 * amount)
    }

    /// 0 changes nothing, 1 is the negative.
    pub fn invert(amount: f32) -> Self {
        Self::per_channel(1.0 - 2.0 * amount, amount)
    }

    /// 1 changes nothing. Cheaper as [`LayerPaint::alpha`](crate::LayerPaint) if it
    /// is the last filter.
    pub fn opacity(amount: f32) -> Self {
        Self::from_rows(IDENTITY, amount)
    }

    /// 0 changes nothing, 1 leaves only shades of gray.
    pub fn grayscale(amount: f32) -> Self {
        const GRAY: [f32; 3] = [0.2126, 0.7152, 0.0722];
        Self::from_rows(mix([GRAY; 3], IDENTITY, 1.0 - amount), 1.0)
    }

    /// 0 changes nothing.
    pub fn sepia(amount: f32) -> Self {
        const SEPIA: [[f32; 3]; 3] = [
            [0.393, 0.769, 0.189],
            [0.349, 0.686, 0.168],
            [0.272, 0.534, 0.131],
        ];
        Self::from_rows(mix(SEPIA, IDENTITY, 1.0 - amount), 1.0)
    }

    /// 0 is gray, 1 changes nothing, more is more colorful.
    pub fn saturate(amount: f32) -> Self {
        Self::from_rows(mix([LUMINANCE; 3], IDENTITY, amount), 1.0)
    }

    /// Turns the color wheel by an angle in radians.
    pub fn hue_rotate(radians: f32) -> Self {
        const SINE: [[f32; 3]; 3] = [
            [-0.213, -0.715, 0.928],
            [0.143, 0.140, -0.283],
            [-0.787, 0.715, 0.072],
        ];
        let (sin, cos) = radians.sin_cos();
        let mut rows = mix([LUMINANCE; 3], IDENTITY, cos);
        for (row, sine) in rows.iter_mut().zip(SINE) {
            for (value, s) in row.iter_mut().zip(sine) {
                *value += s * sin;
            }
        }
        Self::from_rows(rows, 1.0)
    }

    fn per_channel(factor: f32, add: f32) -> Self {
        let mut m = [0.0; 20];
        for channel in 0..3 {
            m[channel * 6] = factor;
            m[channel * 5 + 4] = add;
        }
        m[18] = 1.0;
        Self::ColorMatrix(m)
    }

    fn from_rows(rows: [[f32; 3]; 3], alpha: f32) -> Self {
        let mut m = [0.0; 20];
        for (i, row) in rows.iter().enumerate() {
            m[i * 5..i * 5 + 3].copy_from_slice(row);
        }
        m[18] = alpha;
        Self::ColorMatrix(m)
    }

    /// `None` when it changes nothing, or cannot be used.
    pub(crate) fn canonical(&self) -> Option<Self> {
        let usable_sigma = |v: f32| if v.is_finite() && v > 0.0 { v } else { 0.0 };
        match self {
            Self::Blur(sigma) => {
                let sigma = usable_sigma(*sigma);
                (sigma > 0.0).then_some(Self::Blur(sigma))
            }
            Self::DropShadow(shadow) => shadow.offset.is_finite().then(|| {
                Self::DropShadow(DropShadow {
                    blur_sigma: usable_sigma(shadow.blur_sigma),
                    ..*shadow
                })
            }),
            Self::ColorMatrix(m) => m
                .iter()
                .all(|v| v.is_finite())
                .then_some(Self::ColorMatrix(*m)),
        }
    }
}

const IDENTITY: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
/// As rounded in the definitions of `saturate` and `hue-rotate`.
const LUMINANCE: [f32; 3] = [0.213, 0.715, 0.072];

/// `a` for 0, `b` for 1.
fn mix(a: [[f32; 3]; 3], b: [[f32; 3]; 3], t: f32) -> [[f32; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| a[i][j] + (b[i][j] - a[i][j]) * t))
}

/// Shadow of a box, as in CSS. Much cheaper than a [`DropShadow`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxShadow {
    /// In local units, like all lengths here.
    pub offset: Point,
    /// Standard deviation. The blur radius of CSS is twice as large.
    pub blur_sigma: f32,
    /// How much larger the shadow is than the box, on every side. Shadows that are
    /// `inset` get smaller holes instead.
    pub spread: f32,
    pub color: Color,
    /// Inside of the box, as if it was cut out of a sheet above.
    pub inset: bool,
}

impl BoxShadow {
    /// An outer shadow with the size of the box.
    pub const fn new(offset: Point, blur_sigma: f32, color: Color) -> Self {
        Self {
            offset,
            blur_sigma,
            spread: 0.0,
            color,
            inset: false,
        }
    }

    /// Sets how much larger the shadow is than the box.
    pub const fn with_spread(mut self, spread: f32) -> Self {
        self.spread = spread;
        self
    }

    /// Turns it into a shadow inside of the box.
    pub const fn into_inset(mut self) -> Self {
        self.inset = true;
        self
    }

    pub(crate) fn is_finite(&self) -> bool {
        self.offset.is_finite() && self.blur_sigma.is_finite() && self.spread.is_finite()
    }

    /// The box that casts the shadow, or the hole that light falls through for
    /// `inset`. May be empty.
    pub(crate) fn caster(&self, shape: &RRect) -> RRect {
        let grow = if self.inset {
            -self.spread
        } else {
            self.spread
        };
        let shape = shape.normalized();
        let rect = shape.rect.outset(grow, grow);
        let moved = crate::Rect::from_ltrb(
            rect.left + self.offset.x,
            rect.top + self.offset.y,
            rect.right + self.offset.x,
            rect.bottom + self.offset.y,
        );
        let radii = shape
            .radii
            .map(|r| Radius::new(grown_radius(r.x, grow), grown_radius(r.y, grow)));
        RRect::new(moved, radii)
    }
}

/// CSS Backgrounds 3, section 6.1.1: a radius grows with the box, but less so if
/// it is small. Square corners stay square.
fn grown_radius(radius: f32, by: f32) -> f32 {
    if by <= 0.0 || radius >= by {
        return (radius + by).max(0.0);
    }
    let ratio = radius / by;
    radius + by * (1.0 + (ratio - 1.0).powi(3))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rect;

    fn matrix(filter: &Filter) -> [f32; 20] {
        match filter {
            Filter::ColorMatrix(m) => *m,
            other => panic!("{other:?} is not a matrix"),
        }
    }

    #[test]
    fn neutral_amounts_give_the_identity() {
        let identity = matrix(&Filter::opacity(1.0));
        for filter in [
            Filter::brightness(1.0),
            Filter::contrast(1.0),
            Filter::invert(0.0),
            Filter::grayscale(0.0),
            Filter::sepia(0.0),
            Filter::saturate(1.0),
            Filter::hue_rotate(0.0),
        ] {
            for (a, b) in matrix(&filter).iter().zip(identity) {
                assert!((a - b).abs() < 1e-6, "{filter:?}");
            }
        }
    }

    /// Values from the matrices in the specification, written out for one amount.
    #[test]
    fn matrices_match_the_specification() {
        let assert_row = |filter: Filter, row: usize, expected: [f32; 3]| {
            let m = matrix(&filter);
            for (a, b) in m[row * 5..].iter().zip(expected) {
                assert!((a - b).abs() < 1e-5, "{filter:?} row {row}");
            }
        };
        assert_row(Filter::grayscale(1.0), 1, [0.2126, 0.7152, 0.0722]);
        assert_row(Filter::sepia(1.0), 0, [0.393, 0.769, 0.189]);
        // 0.213 + 0.787s, 0.715 - 0.715s, 0.072 - 0.072s
        assert_row(Filter::saturate(2.0), 0, [1.787, -0.715, -0.072]);
        // cos = 0, sin = 1: the first and the last matrix added up.
        let quarter = Filter::hue_rotate(std::f32::consts::FRAC_PI_2);
        assert_row(quarter.clone(), 0, [0.0, 0.0, 1.0]);
        assert_row(quarter, 2, [-0.574, 1.430, 0.144]);
    }

    #[test]
    fn unusable_filters_are_dropped() {
        assert_eq!(Filter::Blur(0.0).canonical(), None);
        assert_eq!(Filter::Blur(f32::NAN).canonical(), None);
        assert_eq!(Filter::brightness(f32::INFINITY).canonical(), None);
    }

    #[test]
    fn spread_keeps_small_corners_sharp() {
        assert_eq!(grown_radius(0.0, 10.0), 0.0);
        assert_eq!(grown_radius(10.0, 10.0), 20.0);
        assert_eq!(grown_radius(15.0, 10.0), 25.0);
        // 5 + 10 * (1 + (0.5 - 1)^3)
        assert_eq!(grown_radius(5.0, 10.0), 13.75);
        assert_eq!(grown_radius(5.0, -3.0), 2.0);
        assert_eq!(grown_radius(5.0, -9.0), 0.0);
    }

    #[test]
    fn inset_shadows_shrink_the_hole() {
        let shape = RRect::uniform(Rect::from_ltrb(0.0, 0.0, 50.0, 40.0), 8.0);
        let shadow = BoxShadow {
            offset: Point::new(3.0, 4.0),
            blur_sigma: 1.0,
            spread: 5.0,
            color: Color::BLACK,
            inset: true,
        };
        let hole = RRect::uniform(Rect::from_ltrb(8.0, 9.0, 48.0, 39.0), 3.0);
        assert_eq!(shadow.caster(&shape), hole);
    }
}
