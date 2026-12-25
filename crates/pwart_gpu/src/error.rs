use std::fmt;

#[derive(Debug)]
pub enum Error {
    NoAdapter(wgpu::RequestAdapterError),
    NoDevice(wgpu::RequestDeviceError),
    /// sRGB formats make the hardware blend in linear space, unlike CSS (D4).
    SrgbTarget(wgpu::TextureFormat),
    InvalidSize {
        width: u32,
        height: u32,
        max: u32,
    },
    /// The picture needs more memory than one GPU buffer can hold.
    PictureTooLarge {
        what: &'static str,
        size: u64,
        max: u64,
    },
    /// A blend mode needs to read the target, but its texture lacks
    /// `TextureUsages::COPY_SRC`. Add that, or pass a clear color.
    TargetNotReadable,
    /// Reading pixels back from the GPU failed.
    Readback(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAdapter(e) => write!(f, "no usable GPU adapter: {e}"),
            Self::NoDevice(e) => write!(f, "could not create the GPU device: {e}"),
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
                "blending needs a target with COPY_SRC usage, or a clear color"
            ),
            Self::Readback(e) => write!(f, "GPU readback failed: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoAdapter(e) => Some(e),
            Self::NoDevice(e) => Some(e),
            _ => None,
        }
    }
}
