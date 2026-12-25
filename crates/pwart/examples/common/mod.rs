//! What the examples without a window share: they write a PNG.

use std::{error::Error, fs::File, path::Path};

use pwart::{Color, Picture, Pixmap};

/// Draws a picture and saves it in `target/examples`.
pub fn save(
    name: &str,
    picture: &Picture,
    width: u32,
    height: u32,
    background: Color,
) -> Result<(), Box<dyn Error>> {
    let image = match draw(picture, width, height, background) {
        Ok(image) => image,
        Err(error) => {
            println!("drawing on the CPU instead: {error}");
            pwart::raster::render(picture, width, height, Some(background))
        }
    };
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/examples");
    std::fs::create_dir_all(&directory)?;
    let path = directory.join(name);
    let mut encoder = png::Encoder::new(File::create(&path)?, width, height);
    encoder.set_color(png::ColorType::Rgba);
    // Premultiplied, which is the same as long as the background is opaque.
    encoder.write_header()?.write_image_data(image.data())?;
    println!("wrote {}", path.canonicalize()?.display());
    Ok(())
}

/// On the GPU, without a window.
#[cfg(feature = "wgpu")]
fn draw(
    picture: &Picture,
    width: u32,
    height: u32,
    background: Color,
) -> Result<Pixmap, Box<dyn Error>> {
    use pwart::{
        backend::wgpu::WgpuContext,
        gpu::{OFFSCREEN_FORMAT, Offscreen, Renderer, RendererOptions},
    };

    let gpu = WgpuContext::headless()?.backend();
    let mut renderer = Renderer::new(gpu.clone(), RendererOptions::new(OFFSCREEN_FORMAT))?;
    let target = Offscreen::new(&gpu, width, height)?;
    renderer.render(picture, target.texture(), Some(background))?;
    Ok(target.read()?)
}

#[cfg(not(feature = "wgpu"))]
fn draw(_: &Picture, _: u32, _: u32, _: Color) -> Result<Pixmap, Box<dyn Error>> {
    Err("built without wgpu".into())
}
