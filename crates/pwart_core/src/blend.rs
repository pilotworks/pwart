/// How a color is combined with what is already there, the backdrop.
///
/// The names follow Skia. The formulas are those of Compositing and Blending
/// Level 1 (<https://drafts.csswg.org/compositing-1/>), where `Src` is called
/// "copy" and `Plus` "lighter". CSS `mix-blend-mode` uses `SrcOver` ("normal")
/// and the modes from `Multiply` on.
///
/// The order matters: shaders use the numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum BlendMode {
    /// Removes the backdrop.
    Clear,
    /// Replaces the backdrop.
    Src,
    /// Keeps the backdrop: draws nothing.
    Dst,
    /// The source on top of the backdrop. The usual mode.
    #[default]
    SrcOver,
    /// The source behind the backdrop.
    DstOver,
    /// The source, where the backdrop is opaque.
    SrcIn,
    /// The backdrop, where the source is opaque: the source acts as a mask.
    DstIn,
    /// The source, where the backdrop is transparent.
    SrcOut,
    /// Erases the backdrop where the source is opaque.
    DstOut,
    /// The source on top, but only where there is a backdrop.
    SrcAtop,
    /// The backdrop on top, but only where there is a source.
    DstAtop,
    /// Either of them, where the other is transparent.
    Xor,
    /// The sum of both, up to white. CSS `plus-lighter`.
    Plus,
    /// Darkens. White changes nothing.
    Multiply,
    /// Lightens. Black changes nothing.
    Screen,
    /// `Multiply` where the backdrop is dark, `Screen` where it is light.
    Overlay,
    /// The darker of both, for each channel.
    Darken,
    /// The lighter of both, for each channel.
    Lighten,
    /// Brightens the backdrop to reflect the source.
    ColorDodge,
    /// Darkens the backdrop to reflect the source.
    ColorBurn,
    /// `Multiply` where the source is dark, `Screen` where it is light.
    HardLight,
    /// A softer `HardLight`, like a diffuse lamp.
    SoftLight,
    /// How far apart both are, for each channel.
    Difference,
    /// `Difference` with less contrast.
    Exclusion,
    /// The hue of the source, with everything else from the backdrop.
    Hue,
    /// How colorful the source is, with everything else from the backdrop.
    Saturation,
    /// Hue and saturation of the source, with the brightness of the backdrop.
    Color,
    /// The brightness of the source, with the color of the backdrop.
    Luminosity,
}

impl BlendMode {
    /// Every mode, in the order of their numbers.
    pub const ALL: [Self; 28] = [
        Self::Clear,
        Self::Src,
        Self::Dst,
        Self::SrcOver,
        Self::DstOver,
        Self::SrcIn,
        Self::DstIn,
        Self::SrcOut,
        Self::DstOut,
        Self::SrcAtop,
        Self::DstAtop,
        Self::Xor,
        Self::Plus,
        Self::Multiply,
        Self::Screen,
        Self::Overlay,
        Self::Darken,
        Self::Lighten,
        Self::ColorDodge,
        Self::ColorBurn,
        Self::HardLight,
        Self::SoftLight,
        Self::Difference,
        Self::Exclusion,
        Self::Hue,
        Self::Saturation,
        Self::Color,
        Self::Luminosity,
    ];

    /// For these modes, a partly covered pixel can be drawn by fading the source.
    /// For all others, the result has to be faded into the backdrop instead.
    ///
    /// They are also the ones that graphics hardware can do on its own.
    pub fn fades_with_source(self) -> bool {
        matches!(
            self,
            Self::SrcOver | Self::DstOver | Self::DstOut | Self::SrcAtop | Self::Xor | Self::Plus
        )
    }

    /// Whether a fully transparent source leaves the backdrop as it is. The other
    /// modes also change pixels where nothing was drawn into a layer.
    pub fn ignores_transparent_source(self) -> bool {
        !matches!(
            self,
            Self::Clear | Self::Src | Self::SrcIn | Self::DstIn | Self::SrcOut | Self::DstAtop
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_match_the_list() {
        for (i, mode) in BlendMode::ALL.into_iter().enumerate() {
            assert_eq!(mode as usize, i);
        }
    }
}
