use std::{fs::File, io::BufWriter, path::Path};

use pwart_core::Pixmap;

/// Writes a PNG, creating missing parent directories.
pub fn write_png(pixmap: &Pixmap, path: &Path) -> Result<(), png::EncodingError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = BufWriter::new(File::create(path)?);
    let mut encoder = png::Encoder::new(file, pixmap.width(), pixmap.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    // PNG stores non-premultiplied colors.
    let data: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|p| unpremultiply(*p))
        .collect();
    writer.write_image_data(&data)?;
    writer.finish()
}

fn unpremultiply([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    if a == 0 {
        return [0; 4];
    }
    let divide = |v: u8| {
        let (v, a) = (u32::from(v), u32::from(a));
        ((v * 255 + a / 2) / a).min(255) as u8
    };
    [divide(r), divide(g), divide(b), a]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpremultiply_restores_the_color() {
        assert_eq!(unpremultiply([64, 0, 128, 128]), [128, 0, 255, 128]);
        assert_eq!(unpremultiply([10, 20, 30, 255]), [10, 20, 30, 255]);
        assert_eq!(unpremultiply([0, 0, 0, 0]), [0, 0, 0, 0]);
    }
}
