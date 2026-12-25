use std::{error::Error, path::Path};

use pwart::{
    Affine,
    gpu::{GpuContext, Offscreen, Renderer, RendererOptions},
    raster,
};
use pwart_testing::{
    scenes::{BACKGROUND, HEIGHT, WIDTH},
    write_png,
};

use crate::Content;

/// Draws without a window, on the GPU or with the CPU renderer.
pub fn run(content: &Content, path: &Path, cpu: bool) -> Result<(), Box<dyn Error>> {
    let picture = content.picture(Affine::scale(2.0, 2.0));
    let (width, height) = (WIDTH * 2, HEIGHT * 2);
    let pixmap = if cpu {
        raster::render(&picture, width, height, Some(BACKGROUND))
    } else {
        let GpuContext { device, queue, .. } = &GpuContext::headless()?;
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(device, queue, options)?;
        let target = Offscreen::new(device, width, height)?;
        renderer.render(&picture, target.view(), Some(BACKGROUND))?;
        target.read(device, queue)?
    };
    write_png(&pixmap, path)?;
    println!("wrote {}", path.display());
    Ok(())
}
