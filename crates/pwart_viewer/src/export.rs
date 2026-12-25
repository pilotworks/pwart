use std::{error::Error, path::Path};

use pwart::{
    Affine, Pixmap,
    gpu::{OFFSCREEN_FORMAT, Offscreen, Renderer, RendererOptions, hal::Backend},
    raster,
};
use pwart_testing::{
    scenes::{BACKGROUND, HEIGHT, WIDTH},
    write_png,
};

use crate::Content;

/// Draws without a window.
pub fn on_gpu<B: Backend>(backend: &B, content: &Content) -> Result<Pixmap, Box<dyn Error>> {
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(backend.clone(), options)?;
    let target = Offscreen::new(backend, WIDTH * 2, HEIGHT * 2)?;
    let picture = content.picture(Affine::scale(2.0, 2.0));
    renderer.render(&picture, target.texture(), Some(BACKGROUND))?;
    Ok(target.read()?)
}

pub fn on_cpu(content: &Content) -> Pixmap {
    let picture = content.picture(Affine::scale(2.0, 2.0));
    raster::render(&picture, WIDTH * 2, HEIGHT * 2, Some(BACKGROUND))
}

pub fn write(pixmap: &Pixmap, path: &Path) -> Result<(), Box<dyn Error>> {
    write_png(pixmap, path)?;
    println!("wrote {}", path.display());
    Ok(())
}
