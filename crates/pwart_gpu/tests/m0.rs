//! These tests need a GPU adapter.

use pwart_core::{Color, Rect};
use pwart_gpu::{DemoScene, Error, GpuContext, Offscreen, Pixels, Renderer, RendererOptions, wgpu};

const BLUE: Color = Color::new(0.0, 0.0, 1.0, 1.0);
const WHITE_PX: [u8; 4] = [255, 255, 255, 255];
const BLUE_PX: [u8; 4] = [0, 0, 255, 255];

fn render(scene: DemoScene, width: u32, height: u32, clear: Color) -> Pixels {
    let gpu = GpuContext::headless().unwrap();
    let options = RendererOptions {
        target_format: Offscreen::FORMAT,
    };
    let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
    let target = Offscreen::new(&gpu.device, width, height).unwrap();
    renderer.render(scene, target.view(), Some(clear));
    target.read(&gpu.device, &gpu.queue).unwrap()
}

#[test]
fn clear_fills_every_pixel() {
    // 65 * 4 bytes is not a multiple of 256, so this also covers row padding.
    let pixels = render(DemoScene::Clear, 65, 3, BLUE);
    assert_eq!(pixels.data.len(), 65 * 3 * 4);
    assert!(pixels.data.as_chunks().0.iter().all(|p| *p == BLUE_PX));
}

#[test]
fn clear_color_is_premultiplied() {
    let pixels = render(DemoScene::Clear, 1, 1, Color::new(1.0, 0.0, 0.0, 0.2));
    assert_eq!(pixels.get(0, 0), [51, 0, 0, 51]);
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
#[ignore = "M0 exercise 1: write shaders/triangle.wgsl, then remove this line"]
fn triangle_is_visible() {
    let pixels = render(DemoScene::Triangle, 64, 64, Color::WHITE);
    let covered = pixels
        .data
        .as_chunks()
        .0
        .iter()
        .filter(|p| **p != WHITE_PX)
        .count();
    assert!(covered > 0, "no pixel was drawn");
    assert!(covered < 64 * 64, "the triangle covers the whole target");
}

#[test]
#[ignore = "M0 exercise 2: write shaders/rect.wgsl, then remove this line"]
fn rect_covers_exactly_its_pixels() {
    // Off-center on a non-square target, so a flipped axis cannot pass.
    let (left, top, right, bottom) = (10, 5, 40, 20);
    let scene = DemoScene::Rect {
        rect: Rect::from_ltrb(left as f32, top as f32, right as f32, bottom as f32),
        color: BLUE,
    };
    let pixels = render(scene, 100, 50, Color::WHITE);
    for y in 0..50 {
        for x in 0..100 {
            let inside = (left..right).contains(&x) && (top..bottom).contains(&y);
            let expected = if inside { BLUE_PX } else { WHITE_PX };
            assert_eq!(pixels.get(x, y), expected, "at ({x}, {y})");
        }
    }
}
