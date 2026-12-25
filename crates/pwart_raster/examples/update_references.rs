//! Replaces the reference images of scenes that look different now. Look at every
//! image that it names before committing it, and say in the commit why it changed.

use pwart_core::Affine;
use pwart_testing::{ReferenceState, scenes, update_reference};

fn main() -> std::io::Result<()> {
    for scene in scenes::ALL {
        let picture = scene.picture(Affine::IDENTITY);
        let clear = Some(scenes::BACKGROUND);
        let image = pwart_raster::render(&picture, scenes::WIDTH, scenes::HEIGHT, clear);
        let state = update_reference(scene.name, &image)?;
        if state != ReferenceState::Unchanged {
            println!("{state:?}: {}", scene.name);
        }
    }
    Ok(())
}
