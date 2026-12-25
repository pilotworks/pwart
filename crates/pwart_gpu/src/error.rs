use std::fmt;

use pwart_hal::{BackendError, OutOfMemory, TextureFormat};

/// Why a frame, or a renderer, was not possible. Nothing is drawn then.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// sRGB formats make the hardware blend in linear space, unlike CSS (D4).
    SrgbTarget(TextureFormat),
    /// A texture or an image would be empty, or larger than the GPU allows.
    InvalidSize { width: u32, height: u32, max: u32 },
    /// The picture needs more memory than one GPU buffer can hold.
    PictureTooLarge {
        what: &'static str,
        size: u64,
        max: u64,
    },
    /// A blend mode needs to read the target, but its texture cannot be copied. Allow
    /// that when creating it, or pass a clear color.
    TargetNotReadable,
    /// The GPU has no memory left, although the renderer gave back what it had. The next
    /// frame may work, especially after closing something else.
    OutOfMemory,
    /// Pixels read back from the GPU do not have the right size.
    UnexpectedReadback,
    /// In the words of the graphics API.
    Backend(BackendError),
}

impl From<BackendError> for Error {
    fn from(error: BackendError) -> Self {
        Self::Backend(error)
    }
}

impl From<OutOfMemory> for Error {
    fn from(_: OutOfMemory) -> Self {
        Self::OutOfMemory
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SrgbTarget(format) => {
                write!(f, "target format {format:?} is sRGB, use a Unorm format")
            }
            Self::InvalidSize { width, height, max } => {
                write!(f, "invalid size {width}x{height}, expected 1..={max}")
            }
            Self::PictureTooLarge { what, size, max } => {
                write!(
                    f,
                    "picture too large: {what} need {size} bytes, limit is {max}"
                )
            }
            Self::TargetNotReadable => write!(
                f,
                "blending needs a target that can be copied, or a clear color"
            ),
            Self::OutOfMemory => OutOfMemory.fmt(f),
            Self::UnexpectedReadback => write!(f, "GPU readback has the wrong size"),
            Self::Backend(e) => write!(f, "the graphics API reported: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Backend(e) => Some(e),
            _ => None,
        }
    }
}
