use std::{
    fmt,
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::{ColorSpace, Pixmap, Rect};

/// How the colors of an image relate to its alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaType {
    /// Colors are multiplied by alpha already. Decoders rarely do that.
    Premultiplied,
    /// Colors are independent of alpha, as in PNG files.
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
    space: ColorSpace,
    /// The one used last is at the end.
    copies: Mutex<Vec<(CopyKey, Image)>>,
}

/// Which part of an image was changed, and how. The meaning is up to who makes the
/// copy.
pub type CopyKey = [u32; 6];

/// Zooming needs one copy for every halving, and sprites one for each of them.
const MAX_COPIES: usize = 32;

/// Why pixels do not make an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImageError {
    /// The width or the height is zero.
    Empty,
    /// There have to be four bytes for each pixel.
    WrongLength {
        width: u32,
        height: u32,
        /// In bytes.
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
        Ok(Self::new(pixels, ColorSpace::Srgb))
    }

    fn new(pixels: Pixmap, space: ColorSpace) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Self {
            inner: Arc::new(Inner {
                id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                pixels,
                space,
                copies: Mutex::default(),
            }),
        }
    }

    /// The same numbers, but in another space. Photos from phones are often in
    /// `DisplayP3`. Their colors are converted while drawing, which takes a little longer.
    /// Whoever decodes a file has to find out about its space.
    pub fn with_color_space(&self, space: ColorSpace) -> Self {
        if space == self.color_space() {
            return self.clone();
        }
        Self::new(self.pixels().clone(), space)
    }

    /// What the numbers of its colors mean.
    pub fn color_space(&self) -> ColorSpace {
        self.inner.space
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

    /// All of it, for drawing the whole image.
    pub fn bounds(&self) -> Rect {
        Rect::from_ltrb(0.0, 0.0, self.width() as f32, self.height() as f32)
    }

    /// Premultiplied, whatever they were made from.
    pub fn pixels(&self) -> &Pixmap {
        &self.inner.pixels
    }

    /// A smaller copy that was made before, or the result of `make`. Copies live as long
    /// as the image, and all threads share them. If another thread is making one at the
    /// moment, this waits for it.
    ///
    /// For renderers.
    pub fn copy(&self, key: CopyKey, make: impl FnOnce() -> Option<Self>) -> Option<Self> {
        // Entries are complete at all times, so a panic elsewhere does no harm.
        let copies = &self.inner.copies;
        let mut copies = copies.lock().unwrap_or_else(PoisonError::into_inner);
        let known = copies.iter().position(|(k, _)| *k == key);
        let entry = match known {
            Some(index) => copies.remove(index),
            None => (key, make()?),
        };
        if copies.len() >= MAX_COPIES {
            copies.remove(0);
        }
        let copy = entry.1.clone();
        copies.push(entry);
        Some(copy)
    }

    /// Lets a cache notice when the image is gone, without keeping it alive.
    pub fn downgrade(&self) -> WeakImage {
        WeakImage(Arc::downgrade(&self.inner))
    }
}

/// See [`Image::downgrade`].
pub struct WeakImage(Weak<Inner>);

impl WeakImage {
    /// False once the last clone of the image is gone.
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
    fn copies_are_made_once_and_forgotten_after_a_while() {
        let new = || Image::from_rgba8(1, 1, vec![0; 4], AlphaType::Premultiplied).unwrap();
        let image = new();
        let copy = |i: u32| image.copy([i; 6], || Some(new())).unwrap();
        let first = copy(0);
        for i in 1..100 {
            assert_eq!(copy(0), first, "used all the time");
            copy(i);
        }
        let old = image.copy([1; 6], || None);
        assert!(old.is_none(), "not used for a long time");
        assert!(image.clone().copy([99; 6], || None).is_some());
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
