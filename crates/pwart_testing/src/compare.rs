use std::path::PathBuf;

use pwart_core::Pixmap;

use crate::write_png;

/// How far two images may be apart. A mean would hide a single wrong line, so
/// this limits individual pixels instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tolerance {
    /// Allowed difference in any channel.
    pub channel: u8,
    /// Number of pixels that may exceed `channel`.
    pub outliers: usize,
}

impl Tolerance {
    pub const EXACT: Self = Self {
        channel: 0,
        outliers: 0,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Difference {
    /// Largest difference in any channel of any pixel.
    pub max_channel: u8,
    /// Number of pixels beyond the tolerance.
    pub outliers: usize,
}

/// Compares premultiplied channels. Panics when the sizes differ.
pub fn difference(expected: &Pixmap, actual: &Pixmap, tolerance: Tolerance) -> Difference {
    assert_eq!(
        (expected.width(), expected.height()),
        (actual.width(), actual.height()),
        "image sizes differ"
    );
    let mut result = Difference {
        max_channel: 0,
        outliers: 0,
    };
    for (e, a) in expected.pixels().iter().zip(actual.pixels()) {
        let largest = (0..4).map(|i| e[i].abs_diff(a[i])).max().unwrap_or(0);
        result.max_channel = result.max_channel.max(largest);
        result.outliers += usize::from(largest > tolerance.channel);
    }
    result
}

/// Panics when the images differ too much, after saving the expected image, the
/// actual image and the amplified difference under `target/image-failures`.
pub fn assert_images_match(name: &str, expected: &Pixmap, actual: &Pixmap, tolerance: Tolerance) {
    let found = difference(expected, actual, tolerance);
    if found.outliers <= tolerance.outliers {
        return;
    }
    save_images(name, expected, actual);
    panic!("{name}: {found:?} exceeds {tolerance:?}, images saved in target/image-failures");
}

/// Writes both images and the amplified difference to `target/image-failures`.
pub fn save_images(name: &str, expected: &Pixmap, actual: &Pixmap) {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/image-failures");
    let amplified = amplified_difference(expected, actual);
    for (kind, image) in [
        ("expected", expected),
        ("actual", actual),
        ("diff", &amplified),
    ] {
        let path = directory.join(format!("{name}-{kind}.png"));
        if let Err(e) = write_png(image, &path) {
            eprintln!("could not write {}: {e}", path.display());
        }
    }
}

fn amplified_difference(expected: &Pixmap, actual: &Pixmap) -> Pixmap {
    let mut result = Pixmap::new(expected.width(), expected.height());
    let pairs = expected.pixels().iter().zip(actual.pixels());
    for (out, (e, a)) in result.pixels_mut().iter_mut().zip(pairs) {
        let d = |i: usize| e[i].abs_diff(a[i]);
        // Show alpha in every channel, since the output itself is opaque.
        let color = |i: usize| d(i).max(d(3)).saturating_mul(32);
        *out = [color(0), color(1), color(2), 255];
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_pixels_beyond_the_tolerance() {
        let expected = Pixmap::new(3, 1);
        let mut actual = expected.clone();
        actual.pixels_mut()[0] = [1, 0, 0, 0];
        actual.pixels_mut()[2] = [0, 0, 9, 0];
        let tolerance = Tolerance {
            channel: 1,
            outliers: 0,
        };
        assert_eq!(
            difference(&expected, &actual, tolerance),
            Difference {
                max_channel: 9,
                outliers: 1
            }
        );
    }
}
