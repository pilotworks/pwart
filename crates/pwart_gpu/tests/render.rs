//! These tests need a GPU adapter.

use pwart_core::{Affine, Canvas, Color, Paint, Picture, Pixmap, Rect};
use pwart_gpu::{Error, FrameStats, GpuContext, Offscreen, Renderer, RendererOptions, wgpu};
use pwart_testing::{
    Tolerance, assert_images_match, difference, random_picture, scenes, strange_picture,
};

const BLUE: Color = Color::new(0.0, 0.0, 1.0, 1.0);

struct Gpu {
    context: GpuContext,
    renderer: Renderer,
}

impl Gpu {
    fn new() -> Self {
        let context = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let renderer = Renderer::new(&context.device, &context.queue, options).unwrap();
        Self { context, renderer }
    }

    fn render(&mut self, picture: &Picture, width: u32, height: u32, clear: Color) -> Pixmap {
        let GpuContext { device, queue, .. } = &self.context;
        let target = Offscreen::new(device, width, height).unwrap();
        self.renderer
            .render(picture, target.view(), Some(clear))
            .unwrap();
        target.read(device, queue).unwrap()
    }
}

fn record(f: impl FnOnce(&mut Canvas)) -> Picture {
    let mut canvas = Canvas::new(Rect::from_ltrb(0.0, 0.0, 100.0, 50.0));
    f(&mut canvas);
    canvas.finish()
}

#[test]
fn clear_fills_every_pixel() {
    // 65 * 4 bytes is not a multiple of 256, so this also covers row padding.
    let image = Gpu::new().render(&record(|_| {}), 65, 3, BLUE);
    assert_eq!(image.data().len(), 65 * 3 * 4);
    assert!(image.pixels().iter().all(|p| *p == [0, 0, 255, 255]));
}

#[test]
fn clear_color_is_premultiplied() {
    let clear = Color::new(1.0, 0.0, 0.0, 0.2);
    let image = Gpu::new().render(&record(|_| {}), 1, 1, clear);
    assert_eq!(image.pixel(0, 0), [51, 0, 0, 51]);
}

#[test]
fn without_clear_the_target_keeps_its_content() {
    let mut gpu = Gpu::new();
    let GpuContext { device, queue, .. } = &gpu.context;
    let target = Offscreen::new(device, 100, 50).unwrap();
    let left = record(|c| c.draw_rect(Rect::from_ltrb(0.0, 0.0, 50.0, 50.0), &Paint::fill(BLUE)));
    let mut render =
        |picture: &Picture, clear| gpu.renderer.render(picture, target.view(), clear).unwrap();
    render(&record(|_| {}), Some(Color::WHITE));
    render(&left, None);
    let image = target.read(device, queue).unwrap();
    assert_eq!(image.pixel(10, 10), [0, 0, 255, 255]);
    assert_eq!(image.pixel(90, 10), [255, 255, 255, 255]);
}

#[test]
fn srgb_target_is_rejected() {
    let gpu = GpuContext::headless().unwrap();
    let options = RendererOptions {
        target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
    };
    let result = Renderer::new(&gpu.device, &gpu.queue, options);
    assert!(matches!(result, Err(Error::SrgbTarget(_))));
}

#[test]
fn empty_offscreen_is_rejected() {
    let gpu = GpuContext::headless().unwrap();
    let result = Offscreen::new(&gpu.device, 0, 10);
    assert!(matches!(result, Err(Error::InvalidSize { .. })));
}

#[test]
fn pixel_aligned_rect_covers_exactly_its_pixels() {
    // Off-center on a non-square target, so a flipped axis cannot pass.
    let picture = record(|c| {
        c.draw_rect(Rect::from_ltrb(10.0, 5.0, 40.0, 20.0), &Paint::fill(BLUE));
    });
    let image = Gpu::new().render(&picture, 100, 50, Color::WHITE);
    for y in 0..50 {
        for x in 0..100 {
            let inside = (10..40).contains(&x) && (5..20).contains(&y);
            let expected = if inside {
                [0, 0, 255, 255]
            } else {
                [255, 255, 255, 255]
            };
            assert_eq!(image.pixel(x, y), expected, "at ({x}, {y})");
        }
    }
}

#[test]
fn ten_thousand_rects_take_one_draw_call() {
    let mut gpu = Gpu::new();
    let scene = scenes::find("grid_10000").unwrap();
    gpu.render(
        &scene.picture(Affine::IDENTITY),
        scenes::WIDTH,
        scenes::HEIGHT,
        Color::WHITE,
    );
    let expected = FrameStats {
        draw_calls: 1,
        instances: 10_000,
    };
    assert_eq!(gpu.renderer.stats(), expected);
}

#[test]
fn oversized_pictures_are_an_error_and_the_renderer_survives() {
    // Storage bindings are limited to 128 MiB by default, and a transform takes 48 bytes.
    let mut gpu = Gpu::new();
    let limit = gpu.context.device.limits().max_storage_buffer_binding_size;
    let count = limit / 48 + 1;
    let paint = Paint::fill(BLUE);
    let unit = Rect::from_ltrb(0.0, 0.0, 1.0, 1.0);
    let huge = record(|c| {
        for _ in 0..count {
            c.concat(Affine::IDENTITY);
            c.draw_rect(unit, &paint);
        }
    });
    let target = Offscreen::new(&gpu.context.device, 100, 50).unwrap();
    let result = gpu.renderer.render(&huge, target.view(), None);
    assert!(matches!(result, Err(Error::PictureTooLarge { .. })));

    let small = record(|c| c.draw_rect(unit, &paint));
    let image = gpu.render(&small, 100, 50, Color::WHITE);
    assert_eq!(image.pixel(0, 0), [0, 0, 255, 255]);
}

#[test]
fn scenes_match_the_cpu() {
    let mut gpu = Gpu::new();
    for scene in scenes::ALL {
        for (suffix, scale) in [("", 1.0), ("@1.5x", 1.5)] {
            let name = format!("{}{suffix}", scene.name);
            let picture = scene.picture(Affine::scale(scale, scale));
            let width = (scenes::WIDTH as f32 * scale) as u32;
            let height = (scenes::HEIGHT as f32 * scale) as u32;
            let expected = pwart_raster::render(&picture, width, height, Some(scenes::BACKGROUND));
            let actual = gpu.render(&picture, width, height, scenes::BACKGROUND);
            println!("{name}: {:?}", difference(&expected, &actual, CPU_GPU));
            assert_images_match(&name, &expected, &actual, CPU_GPU);
        }
    }
}

#[test]
fn random_pictures_match_the_cpu() {
    let mut gpu = Gpu::new();
    let mut largest = 0;
    for seed in 0..100 {
        let picture = random_picture(seed, 200.0, 150.0, 40);
        let expected = pwart_raster::render(&picture, 200, 150, Some(Color::WHITE));
        let actual = gpu.render(&picture, 200, 150, Color::WHITE);
        largest = largest.max(difference(&expected, &actual, CPU_GPU).max_channel);
        assert_images_match(&format!("random-{seed}"), &expected, &actual, CPU_GPU);
    }
    println!("largest channel difference: {largest}");
}

#[test]
fn strange_input_never_panics() {
    let mut gpu = Gpu::new();
    for seed in 0..300 {
        gpu.render(&strange_picture(seed), 4, 4, Color::WHITE);
    }
}

/// Measured below; see docs/testing.md.
const CPU_GPU: Tolerance = Tolerance {
    channel: 2,
    outliers: 0,
};
