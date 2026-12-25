use std::{
    fmt,
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::Pixmap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaType {
    Premultiplied,
    Unpremultiplied,
}

/// Immutable image. Cloning is cheap and shares the pixels.
///
/// Two images are equal only if one is a clone of the other.
#[derive(Clone)]
pub struct Image {
    inner: Arc<Inner>,
}

struct Inner {
    id: u64,
    pixels: Pixmap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    /// The width or the height is zero.
    Empty,
    WrongLength {
        width: u32,
        height: u32,
        length: usize,
    },
}

impl Image {
    /// Takes tightly packed RGBA8 pixels, top row first.
    pub fn from_rgba8(
        width: u32,
        height: u32,
        mut pixels: Vec<u8>,
        alpha: AlphaType,
    ) -> Result<Self, ImageError> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);

        if width == 0 || height == 0 {
            return Err(ImageError::Empty);
        }
        for pixel in pixels.as_chunks_mut().0 {
            let [r, g, b, a]: [u8; 4] = *pixel;
            let color = match alpha {
                // Color above alpha is not a valid premultiplied color.
                AlphaType::Premultiplied => [r, g, b].map(|v| v.min(a)),
                AlphaType::Unpremultiplied => [r, g, b].map(|v| multiply(v, a)),
            };
            *pixel = [color[0], color[1], color[2], a];
        }
        let length = pixels.len();
        let pixels =
            Pixmap::from_premultiplied(width, height, pixels).ok_or(ImageError::WrongLength {
                width,
                height,
                length,
            })?;
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        Ok(Self {
            inner: Arc::new(Inner { id, pixels }),
        })
    }

    /// Unique for the lifetime of the process, shared by clones.
    pub fn id(&self) -> u64 {
        self.inner.id
    }

    pub fn width(&self) -> u32 {
        self.inner.pixels.width()
    }

    pub fn height(&self) -> u32 {
        self.inner.pixels.height()
    }

    pub fn pixels(&self) -> &Pixmap {
        &self.inner.pixels
    }

    /// Lets a cache notice when the image is gone, without keeping it alive.
    pub fn downgrade(&self) -> WeakImage {
        WeakImage(Arc::downgrade(&self.inner))
    }
}

/// See [`Image::downgrade`].
pub struct WeakImage(Weak<Inner>);

impl WeakImage {
    pub fn is_alive(&self) -> bool {
        self.0.strong_count() > 0
    }
}

impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Image#{}({}x{})", self.id(), self.width(), self.height())
    }
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "the image has no pixels"),
            Self::WrongLength {
                width,
                height,
                length,
            } => write!(
                f,
                "{length} bytes do not make a {width}x{height} RGBA image"
            ),
        }
    }
}

impl std::error::Error for ImageError {}

/// `a * b / 255`, rounded.
fn multiply(a: u8, b: u8) -> u8 {
    ((u32::from(a) * u32::from(b) + 127) / 255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_are_stored_premultiplied() {
        let image = |alpha| Image::from_rgba8(1, 1, vec![255, 100, 0, 128], alpha).unwrap();
        let unpremultiplied = image(AlphaType::Unpremultiplied);
        assert_eq!(unpremultiplied.pixels().pixel(0, 0), [128, 50, 0, 128]);
        let premultiplied = image(AlphaType::Premultiplied);
        assert_eq!(premultiplied.pixels().pixel(0, 0), [128, 100, 0, 128]);
    }

    #[test]
    fn bad_sizes_are_errors() {
        let new = |w, h, len| Image::from_rgba8(w, h, vec![0; len], AlphaType::Premultiplied);
        assert_eq!(new(0, 4, 0), Err(ImageError::Empty));
        assert!(matches!(new(2, 2, 15), Err(ImageError::WrongLength { .. })));
        assert!(matches!(
            new(u32::MAX, u32::MAX, 4),
            Err(ImageError::WrongLength { .. })
        ));
    }

    #[test]
    fn weak_images_notice_the_last_drop() {
        let image = Image::from_rgba8(1, 1, vec![0; 4], AlphaType::Premultiplied).unwrap();
        let weak = image.downgrade();
        let clone = image.clone();
        assert_eq!(clone, image);
        drop(image);
        assert!(weak.is_alive());
        drop(clone);
        assert!(!weak.is_alive());
    }
}
