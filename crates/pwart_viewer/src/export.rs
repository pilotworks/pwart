use std::{error::Error, fs::File, io::BufWriter, path::Path};

use pwart::gpu::{DemoScene, GpuContext, Offscreen, Renderer, RendererOptions};

use crate::BACKGROUND;

const WIDTH: u32 = 800;
const HEIGHT: u32 = 600;

pub fn write_png(scene: DemoScene, path: &Path) -> Result<(), Box<dyn Error>> {
    let gpu = GpuContext::headless()?;
    let options = RendererOptions {
        target_format: Offscreen::FORMAT,
    };
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options)?;
    let target = Offscreen::new(&gpu.device, WIDTH, HEIGHT)?;
    renderer.render(scene, target.view(), Some(BACKGROUND));
    let pixels = target.read(&gpu.device, &gpu.queue)?;

    // PNG stores non-premultiplied alpha. The background is opaque, so every
    // pixel is too and no conversion is needed.
    let file = BufWriter::new(File::create(path)?);
    let mut encoder = png::Encoder::new(file, pixels.width, pixels.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels.data)?;
    writer.finish()?;
    println!("wrote {}", path.display());
    Ok(())
}
