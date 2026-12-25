use pwart_core::Color;

/// How much thicker browsers on macOS make text, as the width of a stroke around the
/// letters, in device pixels. Without it, text looks thin next to them.
///
/// `size` is the font size in device pixels. Large text gets more, but never more than a
/// certain width, and light text gets more than dark text.
///
/// This draws text in the same way, with `scale` device pixels per local unit:
///
/// ```
/// # use pwart_core::{Color, Paint, Stroke};
/// # use pwart_text::macos_smoothing;
/// # let (size, scale, color) = (16.0, 2.0, Color::BLACK);
/// let width = macos_smoothing(size * scale, color) / scale;
/// let paint = Paint::solid(color).with_stroke(Stroke::new(width).with_fill());
/// ```
///
/// The numbers were measured in Chrome. They are only a function of the arguments, and the
/// same on every system. Most text on Windows and Linux has nothing like it.
pub fn macos_smoothing(size: f32, color: Color) -> f32 {
    if !size.is_finite() || size <= 0.0 {
        return 0.0;
    }
    // Only four steps, as in Chrome. Otherwise, text that changes its color would need new
    // masks in every frame.
    let luminance = 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
    let step = (luminance * 4.0).floor().clamp(0.0, 3.0);
    let step = if step.is_nan() { 0.0 } else { step };
    (0.0115 * size).min(0.6) + 0.1 * step
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Widths with as much ink as Chrome 159 has, for "Hamilton lines 1" in Helvetica Neue.
    #[test]
    fn it_is_close_to_what_was_measured() {
        let gray = |v: f32| Color::new(v, v, v, 1.0);
        let green = Color::new(0.0, 1.0, 0.0, 1.0);
        let measured = [
            (Color::BLACK, [0.22, 0.25, 0.35, 0.56, 0.62, 0.60]),
            (
                Color::new(1.0, 0.0, 0.0, 1.0),
                [0.22, 0.25, 0.35, 0.56, 0.62, 0.60],
            ),
            (gray(0.251), [0.32, 0.36, 0.46, 0.67, 0.72, 0.71]),
            (gray(0.502), [0.42, 0.47, 0.56, 0.77, 0.83, 0.82]),
            (green, [0.42, 0.47, 0.56, 0.77, 0.83, 0.82]),
            (gray(0.753), [0.50, 0.57, 0.65, 0.87, 0.92, 0.91]),
            (Color::WHITE, [0.50, 0.57, 0.65, 0.87, 0.92, 0.91]),
        ];
        for (color, widths) in measured {
            for (size, width) in [16.0, 24.0, 32.0, 48.0, 80.0, 128.0]
                .into_iter()
                .zip(widths)
            {
                let found = macos_smoothing(size, color);
                assert!((found - width).abs() < 0.05, "{size} {color:?}: {found}");
            }
        }
    }

    #[test]
    fn strange_numbers_are_harmless() {
        for size in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(macos_smoothing(size, Color::BLACK), 0.0);
        }
        let color = Color::new(f32::NAN, 0.0, 0.0, 1.0);
        assert_eq!(macos_smoothing(100.0, color), 0.6);
    }
}
