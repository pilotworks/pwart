use pwart_core::Affine;
use pwart_testing::{check_reference, scenes};

/// If this fails, compare the images in `target/image-failures`. If the change is
/// intended, run the example `update_references`.
#[test]
fn scenes_look_like_before() {
    for scene in scenes::ALL {
        let picture = scene.picture(Affine::IDENTITY);
        let clear = Some(scenes::BACKGROUND);
        let image = pwart_raster::render(&picture, scenes::WIDTH, scenes::HEIGHT, clear);
        check_reference(scene.name, &image);
    }
}
