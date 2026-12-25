/// Non-premultiplied, sRGB-encoded color with components in `0..=1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Self = Self::new(0.0, 0.0, 0.0, 0.0);
    pub const BLACK: Self = Self::new(0.0, 0.0, 0.0, 1.0);
    pub const WHITE: Self = Self::new(1.0, 1.0, 1.0, 1.0);

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub fn from_rgba8(r: u8, g: u8, b: u8, a: u8) -> Self {
        let f = |v: u8| f32::from(v) / 255.0;
        Self::new(f(r), f(g), f(b), f(a))
    }

    /// `[r * a, g * a, b * a, a]`, the only form used inside the pipeline.
    ///
    /// Components are clamped to `0..=1` first, and NaN becomes 0.
    pub fn premultiplied(self) -> [f32; 4] {
        let [r, g, b, a] = [self.r, self.g, self.b, self.a].map(unit);
        [r * a, g * a, b * a, a]
    }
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

    #[test]
    fn premultiply_sanitizes_components() {
        let c = Color::new(2.0, f32::NAN, -1.0, f32::INFINITY);
        assert_eq!(c.premultiplied(), [1.0, 0.0, 0.0, 1.0]);
    }
}
