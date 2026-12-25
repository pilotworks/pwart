//! Runs everything on Metal, and compares it with `wgpu`.
#![cfg(target_vendor = "apple")]

use pwart_core::{Affine, Picture, Pixmap};
use pwart_gpu::{OFFSCREEN_FORMAT, Offscreen, Renderer, RendererOptions, hal::Backend};
use pwart_metal::MetalBackend as TestBackend;
use pwart_testing::{Tolerance, assert_images_match, random_picture, scenes};
use pwart_wgpu::WgpuContext;

fn backend() -> TestBackend {
    TestBackend::system_default().expect("no GPU with Metal")
}

mod render {
    use super::{TestBackend, backend};

    include!("suite/render.rs");
}

mod tiles {
    use super::{TestBackend, backend};

    include!("suite/tiles.rs");
}

fn draw_all<B: Backend>(backend: &B, pictures: &[(String, Picture)]) -> Vec<Pixmap> {
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(backend.clone(), options).unwrap();
    let target = Offscreen::new(backend, scenes::WIDTH, scenes::HEIGHT).unwrap();
    let mut draw = |picture| {
        let clear = Some(scenes::BACKGROUND);
        renderer.render(picture, target.texture(), clear).unwrap();
        target.read().unwrap()
    };
    pictures.iter().map(|(_, picture)| draw(picture)).collect()
}

/// `wgpu` uses Metal as well here, so the GPU is the same. The shaders are not quite:
/// `wgpu` adds checks for every access, and the compiler then rounds differently in some
/// places. That may move a color by a step, as between the GPU and the CPU.
#[test]
fn both_backends_draw_the_same() {
    let scenes = scenes::ALL
        .iter()
        .map(|scene| (scene.name.to_string(), scene.picture(Affine::IDENTITY)));
    let (width, height) = (scenes::WIDTH as f32, scenes::HEIGHT as f32);
    let random = (0..100).map(|seed| {
        let picture = random_picture(seed, width, height, 60);
        (format!("random-{seed}"), picture)
    });
    let pictures: Vec<_> = scenes.chain(random).collect();
    let on_wgpu = draw_all(&WgpuContext::headless().unwrap().backend(), &pictures);
    let on_metal = draw_all(&backend(), &pictures);
    let tolerance = Tolerance {
        channel: 2,
        outliers: 0,
    };
    let mut identical = 0;
    for (((name, _), a), b) in pictures.iter().zip(&on_wgpu).zip(&on_metal) {
        assert_images_match(&format!("backends-{name}"), a, b, tolerance);
        identical += usize::from(a.pixels() == b.pixels());
    }
    assert!(identical > 100, "only {identical} pictures are identical");
}
