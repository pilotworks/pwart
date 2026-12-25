//! What happens when the GPU has no memory left. No real one can be told to run out of it
//! at a certain moment, so these tests use a backend that only pretends to draw.

use pwart_core::{Affine, Canvas, Color, Filter, LayerPaint, Point, RRect, Rect};
use pwart_gpu::{Error, PathMethod, Renderer, RendererOptions, TileCache, TiledPicture};
use pwart_hal::TextureFormat;
use pwart_testing::{CheckingBackend, scenes};

const OPTIONS: RendererOptions = RendererOptions {
    target_format: TextureFormat::Rgba8Unorm,
};

/// Lets every single allocation fail once. The backend panics if anything is used that
/// does not exist or does not fit.
fn fail_everywhere(
    mut draw: impl FnMut(&mut Renderer<CheckingBackend>, usize) -> Result<(), Error>,
) {
    for index in 0..scenes::ALL.len() {
        for room in 0.. {
            let gpu = CheckingBackend::default();
            let mut renderer = Renderer::new(gpu.clone(), OPTIONS).unwrap();
            renderer.set_path_method(PathMethod::Gpu);
            gpu.set_room(Some(room));
            let result = draw(&mut renderer, index);
            gpu.set_room(None);
            let is_enough = result.is_ok();
            assert!(is_enough || matches!(result, Err(Error::OutOfMemory)));
            draw(&mut renderer, index).expect("there is enough memory again");
            if is_enough {
                break;
            }
        }
    }
}

#[test]
fn a_frame_without_memory_is_an_error_and_the_next_one_works() {
    let target = CheckingBackend::default().target(scenes::WIDTH, scenes::HEIGHT);
    fail_everywhere(|renderer, index| {
        let picture = scenes::ALL[index].picture(Affine::IDENTITY);
        renderer.render(&picture, &target, Some(Color::WHITE))
    });
}

#[test]
fn tiles_survive_a_lack_of_memory() {
    let target = CheckingBackend::default().target(scenes::WIDTH, scenes::HEIGHT);
    fail_everywhere(|renderer, index| {
        let picture = scenes::ALL[index].picture(Affine::IDENTITY);
        let content = TiledPicture {
            picture: &picture,
            area: Rect::from_ltrb(0.0, 0.0, 400.0, 300.0),
            origin: Point::new(0.0, -20.0),
            background: Color::WHITE,
        };
        renderer.render_tiled(&mut TileCache::new(), &content, &target, None)
    });
}

#[test]
fn a_renderer_needs_some_memory() {
    let gpu = CheckingBackend::default();
    gpu.set_room(Some(3));
    let renderer = Renderer::new(gpu, OPTIONS);
    assert!(matches!(renderer, Err(Error::OutOfMemory)));
}

/// Found by the fuzzer. The layer has room for everything that could be blurred into view,
/// so it is larger than the target, which already is as large as a texture can be.
#[test]
fn backdrops_can_be_in_layers_that_are_too_large() {
    let gpu = CheckingBackend::default();
    let mut renderer = Renderer::new(gpu.clone(), OPTIONS).unwrap();
    let everything = Rect::from_ltrb(-1e4, -1e4, 1e4, 1e4);
    let mut canvas = Canvas::new(Rect::default());
    let blur = LayerPaint::new().with_filter(Filter::Blur(20.0));
    canvas.with_layer(None, &blur, |canvas| {
        canvas.filter_backdrop(&RRect::uniform(everything, 0.0), &[Filter::Blur(2.0)]);
    });
    let picture = canvas.finish();
    for (width, height) in [(64, 8192), (8192, 64), (8180, 32)] {
        let target = gpu.target(width, height);
        let clear = Some(Color::WHITE);
        renderer.render(&picture, &target, clear).unwrap();
        assert_eq!(renderer.stats().refused, 0);
    }
}
