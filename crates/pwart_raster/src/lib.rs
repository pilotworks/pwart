//! CPU renderer. The reference that GPU output is checked against, so it favors
//! clarity over speed.
#![forbid(unsafe_code)]

mod rect;

use pwart_core::{Affine, BlendMode, Color, Op, Picture, Pixmap};

/// Draws `picture` on top of `clear`, or on transparent pixels when `None`.
pub fn render(picture: &Picture, width: u32, height: u32, clear: Option<Color>) -> Pixmap {
    let mut pixmap = Pixmap::new(width, height);
    if let Some(color) = clear {
        let pixel = color.premultiplied().map(|v| to_u8(f64::from(v)));
        pixmap.pixels_mut().fill(pixel);
    }

    let mut transform = Affine::IDENTITY;
    let mut saved = Vec::new();
    for op in picture.ops() {
        match *op {
            Op::Save => saved.push(transform),
            Op::Restore => transform = saved.pop().unwrap_or_default(),
            Op::Concat(inner) => transform = inner.then(transform),
            Op::DrawRect { rect, paint } => {
                let paint = &picture.paints()[paint.0 as usize];
                rect::fill(&mut pixmap, rect, transform, paint);
            }
            _ => unimplemented!("{op:?}"),
        }
    }
    pixmap
}

/// Blends one premultiplied color, scaled by `coverage`, onto a pixel.
fn blend(dst: &mut [u8; 4], src: [f64; 4], coverage: f64, mode: BlendMode) {
    let src = src.map(|v| v * coverage);
    for (d, s) in dst.iter_mut().zip(src) {
        let backdrop = f64::from(*d) / 255.0;
        *d = to_u8(match mode {
            BlendMode::SrcOver => s + backdrop * (1.0 - src[3]),
            BlendMode::Plus => s + backdrop,
        });
    }
}

fn to_u8(v: f64) -> u8 {
    // A float to int cast saturates, so values above 1 become 255.
    (v * 255.0).round() as u8
}
