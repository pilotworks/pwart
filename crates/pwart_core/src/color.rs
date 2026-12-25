/// Non-premultiplied, sRGB-encoded color.
///
/// Components from 0 to 1 are what every screen can show. Colors that are more saturated or
/// brighter than that lie outside, and only appear on targets with a [`ColorRange::Wide`].
/// All others show the closest component. See [`from_space`](Self::from_space).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    /// Transparent black, the same as CSS `transparent`.
    pub const TRANSPARENT: Self = Self::new(0.0, 0.0, 0.0, 0.0);
    pub const BLACK: Self = Self::new(0.0, 0.0, 0.0, 1.0);
    pub const WHITE: Self = Self::new(1.0, 1.0, 1.0, 1.0);

    /// Components from 0 to 1, and beyond for wide color.
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// The usual notation of colors: components from 0 to 255.
    pub fn from_rgba8(r: u8, g: u8, b: u8, a: u8) -> Self {
        let f = |v: u8| f32::from(v) / 255.0;
        Self::new(f(r), f(g), f(b), f(a))
    }

    /// The same color with another alpha.
    #[must_use]
    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    /// A color with components from 0 to 1 in another space, with an alpha of 1.
    pub fn from_space(space: ColorSpace, r: f32, g: f32, b: f32) -> Self {
        let [r, g, b] = space.to_srgb([r, g, b]);
        Self::new(r, g, b, 1.0)
    }

    /// Shines `factor` times as bright. White times 2 is twice as bright as normal white, if
    /// the screen can do that.
    pub fn brightened(self, factor: f32) -> Self {
        let light = |v: f32| encode_srgb(decode_srgb(v) * factor);
        Self::new(light(self.r), light(self.g), light(self.b), self.a)
    }

    /// `[r * a, g * a, b * a, a]`, the only form used inside the pipeline.
    ///
    /// Components are clamped to `0..=1` first, and NaN becomes 0.
    pub fn premultiplied(self) -> [f32; 4] {
        self.premultiplied_in(ColorRange::Standard)
    }

    /// The same for a certain kind of target.
    pub fn premultiplied_in(self, range: ColorRange) -> [f32; 4] {
        let a = unit(self.a);
        let [r, g, b] = [self.r, self.g, self.b].map(|v| range.limit(v) * a);
        [r, g, b, a]
    }
}

/// Which colors a target can hold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorRange {
    /// Components from 0 to 1.
    #[default]
    Standard,
    /// Also outside of that, for wide color and HDR. Still encoded like sRGB, with the same
    /// curve mirrored for negative numbers. Systems call this extended sRGB.
    Wide,
}

impl ColorRange {
    /// The largest component. More than 1000 times as bright as white.
    pub const fn max(self) -> f32 {
        match self {
            Self::Standard => 1.0,
            Self::Wide => 32.0,
        }
    }

    /// The smallest component.
    pub const fn min(self) -> f32 {
        match self {
            Self::Standard => 0.0,
            Self::Wide => -32.0,
        }
    }

    /// The closest possible component. NaN becomes 0.
    pub fn limit(self, v: f32) -> f32 {
        if v.is_nan() {
            0.0
        } else {
            v.clamp(self.min(), self.max())
        }
    }
}

/// What the numbers of a color mean.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorSpace {
    /// The usual one, of the web and most images.
    #[default]
    Srgb,
    /// More saturated colors, as on the screens of phones and laptops. CSS `display-p3`.
    DisplayP3,
    /// Even more, for television. CSS `rec2020`.
    Rec2020,
}

impl ColorSpace {
    /// Rows of the matrix to linear sRGB. Must match `shape.wgsl`.
    const fn matrix(self) -> [[f64; 3]; 3] {
        match self {
            Self::Srgb => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            Self::DisplayP3 => [
                [1.224_940_176_3, -0.224_940_176_3, 0.0],
                [-0.042_056_954_7, 1.042_056_954_7, 0.0],
                [-0.019_637_554_6, -0.078_636_045_6, 1.098_273_600_1],
            ],
            Self::Rec2020 => [
                [1.660_491_002_1, -0.587_641_138_8, -0.072_849_863_3],
                [-0.124_550_474_5, 1.132_899_897_1, -0.008_349_422_6],
                [-0.018_150_763_4, -0.100_578_898_0, 1.118_729_661_4],
            ],
        }
    }

    /// Not premultiplied. The result can be outside of `0..=1`.
    pub fn to_srgb(self, color: [f32; 3]) -> [f32; 3] {
        if self == Self::Srgb {
            return color;
        }
        let linear = color.map(|v| match self {
            Self::Rec2020 => decode_rec2020(v),
            _ => decode_srgb(v),
        });
        self.matrix().map(|row| {
            let sum: f64 = row.iter().zip(linear).map(|(m, v)| m * f64::from(v)).sum();
            encode_srgb(sum as f32)
        })
    }
}

/// From an encoded component to an amount of light.
fn decode_srgb(v: f32) -> f32 {
    let size = v.abs();
    let light = if size <= 0.04045 {
        size / 12.92
    } else {
        ((size + 0.055) / 1.055).powf(2.4)
    };
    light.copysign(v)
}

fn encode_srgb(light: f32) -> f32 {
    let size = light.abs();
    let v = if size <= 0.003_130_8 {
        size * 12.92
    } else {
        1.055 * size.powf(1.0 / 2.4) - 0.055
    };
    v.copysign(light)
}

fn decode_rec2020(v: f32) -> f32 {
    const ALPHA: f32 = 1.099_296_8;
    const BETA: f32 = 0.018_053_97;
    let size = v.abs();
    let light = if size < BETA * 4.5 {
        size / 4.5
    } else {
        ((size + ALPHA - 1.0) / ALPHA).powf(1.0 / 0.45)
    };
    light.copysign(v)
}

/// Clamps to `0..=1`, mapping NaN to 0.
pub(crate) fn unit(v: f32) -> f32 {
    if v > 0.0 { v.min(1.0) } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiply_scales_rgb_but_not_alpha() {
        let c = Color::new(1.0, 0.5, 0.0, 0.5);
        assert_eq!(c.premultiplied(), [0.5, 0.25, 0.0, 0.5]);
    }

    /// Expected values from the examples of CSS Color 4 and its test suite.
    #[test]
    fn other_spaces_reach_outside_of_srgb() {
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-3);
        let red = ColorSpace::DisplayP3.to_srgb([1.0, 0.0, 0.0]);
        assert!(near(red, [1.0930, -0.2267, -0.1501]), "{red:?}");
        let green = ColorSpace::DisplayP3.to_srgb([0.0, 1.0, 0.0]);
        assert!(near(green, [-0.5116, 1.0183, -0.3107]), "{green:?}");
        // Gray is the same everywhere.
        for space in [ColorSpace::DisplayP3, ColorSpace::Rec2020] {
            let white = space.to_srgb([1.0; 3]);
            assert!(near(white, [1.0; 3]), "{space:?}: {white:?}");
        }
    }

    #[test]
    fn brightness_counts_in_light() {
        let twice = Color::WHITE.brightened(2.0);
        assert!((decode_srgb(twice.r) - 2.0).abs() < 1e-5);
        let same = Color::new(0.2, -0.3, 0.7, 0.5).brightened(1.0);
        assert!((same.g + 0.3).abs() < 1e-5 && same.a == 0.5);
    }

    #[test]
    fn wide_targets_keep_what_others_cut_off() {
        let c = Color::new(1.5, -0.25, f32::NAN, 0.5);
        assert_eq!(
            c.premultiplied_in(ColorRange::Wide),
            [0.75, -0.125, 0.0, 0.5]
        );
        assert_eq!(c.premultiplied(), [0.5, 0.0, 0.0, 0.5]);
        let huge = Color::new(f32::INFINITY, 0.0, 0.0, 9.0);
        assert_eq!(
            huge.premultiplied_in(ColorRange::Wide),
            [32.0, 0.0, 0.0, 1.0]
        );
    }

    #[test]
    fn premultiply_sanitizes_components() {
        let c = Color::new(2.0, f32::NAN, -1.0, f32::INFINITY);
        assert_eq!(c.premultiplied(), [1.0, 0.0, 0.0, 1.0]);
    }
}
