//! Runs everything on `wgpu`. These tests need a GPU adapter.

use pwart_wgpu::{WgpuBackend as TestBackend, WgpuContext};

fn backend() -> TestBackend {
    WgpuContext::headless().unwrap().backend()
}

mod render {
    use super::{TestBackend, backend};

    include!("suite/render.rs");
}

mod tiles {
    use super::{TestBackend, backend};

    include!("suite/tiles.rs");
}

/// Nothing that a picture consists of may live on the GPU only.
#[test]
fn everything_can_be_drawn_again_after_losing_the_device() {
    use pwart_core::{Affine, Color, Picture};
    use pwart_gpu::{OFFSCREEN_FORMAT, Offscreen, Renderer, RendererOptions, hal::Backend};
    use pwart_testing::{Tolerance, assert_images_match, scenes};

    let picture = scenes::find("card").unwrap().picture(Affine::IDENTITY);
    let draw = |context: &WgpuContext, picture: &Picture| {
        let backend = context.backend();
        let options = RendererOptions {
            target_format: OFFSCREEN_FORMAT,
        };
        let mut renderer = Renderer::new(backend.clone(), options).unwrap();
        let target = Offscreen::new(&backend, scenes::WIDTH, scenes::HEIGHT).unwrap();
        let clear = Some(Color::WHITE);
        renderer.render(picture, target.texture(), clear).unwrap();
        (target.read().unwrap(), renderer, target)
    };
    let context = WgpuContext::headless().unwrap();
    let (before, mut renderer, target) = draw(&context, &picture);
    assert!(!context.backend().is_lost());
    context.device.destroy();
    let _ = context.device.poll(pwart_wgpu::wgpu::PollType::Poll);
    assert!(context.backend().is_lost());
    // The host may notice only later. Until then, nothing may panic.
    let _ = renderer.render(&picture, target.texture(), Some(Color::WHITE));

    let (after, ..) = draw(&WgpuContext::headless().unwrap(), &picture);
    assert_images_match("lost", &before, &after, Tolerance::EXACT);
}
