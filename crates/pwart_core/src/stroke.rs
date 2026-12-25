use std::sync::Arc;

/// Fill a shape, or draw along its edge.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum PaintStyle {
    /// Covers the inside.
    #[default]
    Fill,
    /// Draws a line along the edge.
    Stroke(Stroke),
}

/// Shape of the corners of a stroke.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Join {
    /// Pointed. Very sharp corners become `Bevel`, see [`Stroke::miter_limit`].
    #[default]
    Miter,
    /// An arc around the corner.
    Round,
    /// Cut off.
    Bevel,
}

/// Shape of the ends of a stroke, and of every dash.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Cap {
    /// Ends exactly at the end of the path.
    #[default]
    Butt,
    /// Half a circle beyond the end.
    Round,
    /// Half a square beyond the end.
    Square,
}

/// A line of constant width, centered on a path.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    /// In local units. Nothing is drawn unless this is positive: there are no
    /// implicit hairlines.
    pub width: f32,
    pub join: Join,
    pub cap: Cap,
    /// How far the point of a `Miter` join may reach, as a multiple of the width.
    /// At the default of 4, corners below about 29 degrees are cut off.
    pub miter_limit: f32,
    pub dash: Option<Dash>,
    /// Whether to cover the inside of the path as well, see [`with_fill`](Self::with_fill).
    pub fills: bool,
}

/// Lengths of dashes and gaps, alternating, in local units.
#[derive(Clone, Debug, PartialEq)]
pub struct Dash {
    /// Begins with a dash. An odd number of lengths is repeated once, so that
    /// `[5]` means dashes and gaps of 5. If any length is negative, or if all are
    /// zero, the line is solid.
    pub lengths: Arc<[f32]>,
    /// Where in the pattern each contour begins.
    pub offset: f32,
}

impl Stroke {
    /// A solid line with `Miter` joins and `Butt` caps. `width` is in local units.
    pub const fn new(width: f32) -> Self {
        Self {
            width,
            join: Join::Miter,
            cap: Cap::Butt,
            miter_limit: 4.0,
            dash: None,
            fills: false,
        }
    }

    /// Sets the shape of corners.
    pub const fn with_join(mut self, join: Join) -> Self {
        self.join = join;
        self
    }

    /// Sets the shape of ends, also those of dashes.
    pub const fn with_cap(mut self, cap: Cap) -> Self {
        self.cap = cap;
        self
    }

    /// Sets how far `Miter` joins may reach, as a multiple of the width.
    pub const fn with_miter_limit(mut self, limit: f32) -> Self {
        self.miter_limit = limit;
        self
    }

    /// Alternates between dashes and gaps of these lengths. `offset` is where to begin.
    pub fn with_dash(mut self, lengths: &[f32], offset: f32) -> Self {
        self.dash = Some(Dash {
            lengths: lengths.into(),
            offset,
        });
        self
    }

    /// Covers the inside of the path as well, as a single shape that is larger than the
    /// path by half of the width on every side. Makes text bolder.
    ///
    /// Without a width, only the inside is left.
    pub const fn with_fill(mut self) -> Self {
        self.fills = true;
        self
    }

    /// The same line in a space where everything is `factor` times as large. `None` if
    /// nothing is left of it, or if it has no usable size there.
    pub fn scaled(&self, factor: f32) -> Option<Self> {
        let scaled = Self {
            width: self.width * factor,
            dash: self.dash.as_ref().map(|dash| Dash {
                lengths: dash.lengths.iter().map(|v| v * factor).collect(),
                offset: dash.offset * factor,
            }),
            ..self.clone()
        };
        scaled.canonical()
    }

    /// Whether this is the same as filling the path.
    pub(crate) fn is_fill_only(&self) -> bool {
        self.fills && self.width.is_finite() && self.width <= 0.0
    }

    /// Resolves the edge cases. `None` means there is nothing to draw.
    pub(crate) fn canonical(&self) -> Option<Self> {
        if !self.width.is_finite() || self.width <= 0.0 {
            return None;
        }
        Some(Self {
            // 1 is the smallest value with a meaning. It also replaces NaN.
            miter_limit: self.miter_limit.max(1.0),
            dash: self.dash.as_ref().and_then(Dash::canonical),
            ..self.clone()
        })
    }
}

impl Dash {
    /// `None` for a solid line.
    fn canonical(&self) -> Option<Self> {
        let is_usable = self.lengths.iter().all(|v| v.is_finite() && *v >= 0.0);
        let sum: f32 = self.lengths.iter().sum();
        if !is_usable || !sum.is_finite() || sum <= 0.0 {
            return None;
        }
        let lengths = if self.lengths.len().is_multiple_of(2) {
            self.lengths.clone()
        } else {
            self.lengths.repeat(2).into()
        };
        let offset = if self.offset.is_finite() {
            self.offset
        } else {
            0.0
        };
        Some(Self { lengths, offset })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusable_widths_draw_nothing() {
        for width in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(Stroke::new(width).canonical(), None);
        }
    }

    #[test]
    fn scaling_never_makes_unusable_widths() {
        assert_eq!(Stroke::new(3.0).scaled(2.0), Some(Stroke::new(6.0)));
        assert_eq!(Stroke::new(30.0).scaled(1e38), None);
        assert_eq!(Stroke::new(1e-30).scaled(1e-30), None);
    }

    #[test]
    fn odd_dash_patterns_are_repeated() {
        let stroke = Stroke::new(1.0).with_dash(&[1.0, 2.0, 3.0], f32::NAN);
        let dash = stroke.canonical().unwrap().dash.unwrap();
        assert_eq!(&dash.lengths[..], [1.0, 2.0, 3.0, 1.0, 2.0, 3.0]);
        assert_eq!(dash.offset, 0.0);
    }

    #[test]
    fn unusable_dash_patterns_mean_a_solid_line() {
        for lengths in [&[][..], &[0.0, 0.0], &[5.0, -1.0], &[5.0, f32::NAN]] {
            let stroke = Stroke::new(1.0).with_dash(lengths, 0.0);
            assert_eq!(stroke.canonical().unwrap().dash, None, "{lengths:?}");
        }
    }

    #[test]
    fn miter_limits_below_one_mean_one() {
        for limit in [0.0, f32::NAN] {
            let stroke = Stroke::new(1.0).with_miter_limit(limit);
            assert_eq!(stroke.canonical().unwrap().miter_limit, 1.0);
        }
    }
}
