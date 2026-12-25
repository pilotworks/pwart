// These tests need a GPU adapter.

use pwart_core::{
    Affine, AlphaType, Canvas, Color, FillRule, Filter, GlyphRun, Image, LayerPaint, Paint, Path, PathBuilder,
    Picture, Pixmap, Point, PositionedGlyph, RRect, Rect, Shader,
};
use pwart_gpu::{
    Error, OFFSCREEN_FORMAT, Offscreen, Renderer, RendererOptions,
    hal::{Backend, TextureFormat},
};
use pwart_testing::{
    Tolerance, assert_images_match, difference, save_images, fonts, random_path, random_picture, scenes,
    strange_picture,
};

const BLUE: Color = Color::new(0.0, 0.0, 1.0, 1.0);

struct Gpu {
    backend: TestBackend,
    renderer: Renderer<TestBackend>,
}

/// Whether the GPU rounds colors to 8 bits before it blends them, and not only afterwards.
/// Two of the software renderers in CI do. Both are allowed, and every blend can then be off
/// by one more.
fn rounds_early(gpu: &mut Gpu) -> bool {
    let gray = |v: f32| Color::new(v / 255.0, v / 255.0, v / 255.0, 1.0);
    // 0.4 steps of color and a fifth of alpha, on every shade of gray.
    let faint = Color::new(2.0 / 255.0, 2.0 / 255.0, 2.0 / 255.0, 0.2);
    let picture = record(|c| {
        for i in 0..256_u16 {
            let pixel = Rect::from_xywh(f32::from(i), 0.0, 1.0, 1.0);
            c.draw_rect(pixel, &Paint::solid(gray(i.into())));
        }
        c.draw_rect(Rect::from_xywh(0.0, 0.0, 256.0, 1.0), &Paint::solid(faint));
    });
    let actual = gpu.render(&picture, 256, 1, Color::BLACK);
    let expected = pwart_raster::render(&picture, 256, 1, Some(Color::BLACK));
    let found = difference(&expected, &actual, Tolerance::EXACT);
    assert!(found.max_channel <= 1, "a single blend is off by more than 1: {found:?}");
    found.outliers > 0
}

impl Gpu {
    fn new() -> Self {
        let backend = backend();
        let options = RendererOptions::new(OFFSCREEN_FORMAT);
        let renderer = Renderer::new(backend.clone(), options).unwrap();
        Self { backend, renderer }
    }

    fn render(&mut self, picture: &Picture, width: u32, height: u32, clear: Color) -> Pixmap {
        let target = Offscreen::new(&self.backend, width, height).unwrap();
        self.renderer
            .render(picture, target.texture(), Some(clear))
            .unwrap();
        target.read().unwrap()
    }
}

fn record(f: impl FnOnce(&mut Canvas)) -> Picture {
    let mut canvas = Canvas::new();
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
    let target = Offscreen::new(&gpu.backend, 100, 50).unwrap();
    let left = record(|c| c.draw_rect(Rect::from_ltrb(0.0, 0.0, 50.0, 50.0), &Paint::solid(BLUE)));
    let mut render =
        |picture: &Picture, clear| gpu.renderer.render(picture, target.texture(), clear).unwrap();
    render(&record(|_| {}), Some(Color::WHITE));
    render(&left, None);
    let image = target.read().unwrap();
    assert_eq!(image.pixel(10, 10), [0, 0, 255, 255]);
    assert_eq!(image.pixel(90, 10), [255, 255, 255, 255]);
}

#[test]
fn srgb_target_is_rejected() {
    let gpu = backend();
    let options = RendererOptions::new(TextureFormat::Rgba8UnormSrgb);
    let result = Renderer::new(gpu, options);
    assert!(matches!(result, Err(Error::SrgbTarget(_))));
}

#[test]
fn empty_offscreen_is_rejected() {
    let gpu = backend();
    let result = Offscreen::new(&gpu, 0, 10);
    assert!(matches!(result, Err(Error::InvalidSize { .. })));
}

#[test]
fn pixel_aligned_rect_covers_exactly_its_pixels() {
    // Off-center on a non-square target, so a flipped axis cannot pass.
    let picture = record(|c| {
        c.draw_rect(Rect::from_ltrb(10.0, 5.0, 40.0, 20.0), &Paint::solid(BLUE));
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
    let stats = gpu.renderer.stats();
    let counts = (stats.draw_calls, stats.instances, stats.passes);
    assert_eq!(counts, (1, 10_000, 1));
    assert_eq!(stats.masks_rasterized, 0);
    // Every instance takes 52 bytes, and every color 96.
    let bytes = stats.uploaded_bytes;
    assert!((520_000..1_600_000).contains(&bytes), "{bytes} bytes");
}

#[test]
fn oversized_pictures_are_an_error_and_the_renderer_survives() {
    // Storage bindings are limited to 128 MiB by default, and a transform takes 48 bytes.
    let mut gpu = Gpu::new();
    let limit = gpu.backend.capabilities().max_storage_buffer_size;
    let count = limit / 48 + 1;
    let paint = Paint::solid(BLUE);
    let unit = Rect::from_ltrb(0.0, 0.0, 1.0, 1.0);
    let huge = record(|c| {
        for _ in 0..count {
            c.concat(Affine::IDENTITY);
            c.draw_rect(unit, &paint);
        }
    });
    let target = Offscreen::new(&gpu.backend, 100, 50).unwrap();
    let result = gpu.renderer.render(&huge, target.texture(), None);
    assert!(matches!(result, Err(Error::PictureTooLarge { .. })));

    let small = record(|c| c.draw_rect(unit, &paint));
    let image = gpu.render(&small, 100, 50, Color::WHITE);
    assert_eq!(image.pixel(0, 0), [0, 0, 255, 255]);
}

#[test]
fn scenes_match_the_cpu() {
    let mut gpu = Gpu::new();
    let rounds_early = rounds_early(&mut gpu);
    println!("rounds before blending: {rounds_early}");
    // Reports all of them, because one scene alone says little about a GPU.
    let mut failures = Vec::new();
    for scene in scenes::ALL {
        for (suffix, scale) in [("", 1.0), ("@1.5x", 1.5)] {
            let name = format!("{}{suffix}", scene.name);
            let picture = scene.picture(Affine::scale(scale, scale));
            let width = (scenes::WIDTH as f32 * scale) as u32;
            let height = (scenes::HEIGHT as f32 * scale) as u32;
            let expected = pwart_raster::render(&picture, width, height, Some(scenes::BACKGROUND));
            let actual = gpu.render(&picture, width, height, scenes::BACKGROUND);
            let tolerance = scene.tolerance(rounds_early);
            let found = difference(&expected, &actual, tolerance);
            println!("{name}: {found:?}");
            if found.outliers > tolerance.outliers {
                save_images(&name, &expected, &actual);
                failures.push(format!("{name}: {found:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The soft edge of a slanted corner is outside of the pixels that were copied.
/// Whatever an old texture has there must not show up.
#[test]
fn backdrop_filters_never_show_leftovers() {
    let mut gpu = Gpu::new();
    let leftovers = record(|c| {
        c.filter_backdrop(
            &RRect::uniform(Rect::from_ltrb(0.0, 0.0, 100.0, 50.0), 0.0),
            &[Filter::invert(0.5)],
        );
    });
    let slanted = record(|c| {
        c.concat(Affine::skew(3.0, 0.0).then(Affine::translate(0.3, 10.6)));
        let shape = RRect::uniform(Rect::from_ltrb(0.0, 0.0, 30.0, 15.0), 0.0);
        c.filter_backdrop(&shape, &[Filter::Blur(2.0)]);
    });
    gpu.render(&leftovers, 100, 50, Color::BLACK);
    // White, blurred, is still white.
    let image = gpu.render(&slanted, 100, 50, Color::WHITE);
    assert!(image.pixels().iter().all(|p| *p == [255; 4]));
}

#[test]
fn random_pictures_match_the_cpu() {
    let mut gpu = Gpu::new();
    let mut largest = 0;
    for seed in 0..100 {
        let picture = random_picture(seed, 200.0, 150.0, 40);
        let expected = pwart_raster::render(&picture, 200, 150, Some(Color::WHITE));
        let actual = gpu.render(&picture, 200, 150, Color::WHITE);
        largest = largest.max(difference(&expected, &actual, RANDOM).max_channel);
        assert_images_match(&format!("random-{seed}"), &expected, &actual, RANDOM);
    }
    println!("largest channel difference: {largest}");
}

fn square_path(size: f32) -> Path {
    let mut builder = PathBuilder::new();
    builder.add_rect(Rect::from_ltrb(0.0, 0.0, size, size));
    builder.finish(FillRule::NonZero)
}

#[test]
fn scrolling_by_whole_pixels_reuses_masks() {
    let mut gpu = Gpu::new();
    let paths: Vec<Path> = (0..20).map(|i| random_path(i, 60.0, 60.0)).collect();
    let mut draw = |scroll: f32| {
        let picture = record(|c| {
            c.concat(Affine::translate(0.0, scroll));
            for (i, path) in paths.iter().enumerate() {
                c.with_save(|c| {
                    let (x, y) = ((i % 5) as f32 * 40.3, (i / 5) as f32 * 40.7);
                    c.concat(Affine::translate(x, y));
                    c.draw_path(path, &Paint::solid(BLUE).with_alpha(0.5));
                });
            }
        });
        let image = gpu.render(&picture, 200, 150, Color::WHITE);
        let expected = pwart_raster::render(&picture, 200, 150, Some(Color::WHITE));
        assert_images_match(&format!("scroll{scroll}"), &expected, &image, CPU_GPU);
        gpu.renderer.stats().masks_rasterized
    };
    assert_eq!(draw(0.0), 20);
    assert_eq!(draw(0.0), 0);
    for step in 1..40 {
        // Rounding errors in the position differ from step to step.
        assert_eq!(draw(-3.0 * step as f32), 0, "step {step}");
    }
    assert!(draw(-7.5) > 0);
}

/// The point of caching glyphs: a page of text costs nothing after the first
/// frame, wherever it is scrolled to.
#[test]
fn scrolling_text_rasterizes_no_glyph_twice() {
    let mut gpu = Gpu::new();
    let lines: Vec<_> = (0..60)
        .map(|i| {
            let text = format!("Dòng {i}: Tiếng Việt có nhiều dấu, cuộn không vẽ lại.");
            fonts::shape(fonts::sans(), &text, 14.0)
        })
        .collect();
    let mut draw = |scroll: f32| {
        let picture = record(|c| {
            c.concat(Affine::translate(0.0, -scroll));
            for (i, line) in lines.iter().enumerate() {
                let origin = Point::new(8.0, 20.0 * i as f32 + 16.0);
                c.draw_glyphs(&line.run, origin, &Paint::solid(Color::BLACK));
            }
        });
        gpu.render(&picture, 400, 1300, Color::WHITE);
        let stats = gpu.renderer.stats();
        assert_eq!(stats.draw_calls, 1);
        assert!(stats.instances > 500);
        stats.masks_rasterized
    };
    let first = draw(0.0);
    // Far fewer masks than glyphs, because letters repeat.
    assert!((20..400).contains(&first), "{first}");
    for step in 1..50 {
        assert_eq!(draw(step as f32 * 3.37), 0, "step {step}");
    }
}

#[test]
fn composed_and_decomposed_vietnamese_look_the_same() {
    let mut gpu = Gpu::new();
    let mut draw = |text| {
        let shaped = fonts::shape(fonts::sans(), text, 30.0);
        let picture = record(|c| {
            c.draw_glyphs(
                &shaped.run,
                Point::new(5.0, 35.0),
                &Paint::solid(Color::BLACK),
            );
        });
        gpu.render(&picture, 100, 50, Color::WHITE)
    };
    let composed = draw("ẫ ợ ỹ");
    assert!(composed.pixels().contains(&[0, 0, 0, 255]));
    assert_eq!(composed, draw("a\u{302}\u{303} o\u{31b}\u{323} y\u{303}"));
}

/// Many sizes, as while zooming. Old glyphs have to make room, and what is drawn
/// must be right every time.
#[test]
fn glyphs_stay_correct_while_the_atlas_reuses_pages() {
    let mut gpu = Gpu::new();
    // More than ten glyphs on top of each other.
    let tolerance = Tolerance {
        channel: if rounds_early(&mut gpu) { 3 } else { 2 },
        outliers: 0,
    };
    let alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    for step in 0..100 {
        let size = 60.0 + 4.0 * step as f32;
        let shaped = fonts::shape(fonts::sans(), alphabet, size);
        let picture = record(|c| {
            // Everything lies on the target, so nothing is skipped.
            for (i, glyph) in shaped.run.glyphs.iter().enumerate() {
                let run = GlyphRun {
                    glyphs: [PositionedGlyph {
                        offset: Point::default(),
                        ..*glyph
                    }]
                    .into(),
                    ..shaped.run.clone()
                };
                let origin = Point::new((i % 13) as f32 * 30.0, 90.0 + (i / 13) as f32 * 50.0);
                c.draw_glyphs(&run, origin, &Paint::solid(BLUE).with_alpha(0.3));
            }
        });
        let actual = gpu.render(&picture, 400, 300, Color::WHITE);
        if step % 9 == 0 {
            let expected = pwart_raster::render(&picture, 400, 300, Some(Color::WHITE));
            assert_images_match(&format!("zoom{step}"), &expected, &actual, tolerance);
        }
    }
}

/// Fills the atlas until it has to grow, both in pages and in page size, and
/// checks that masks from before survive.
#[test]
fn masks_survive_a_growing_atlas() {
    let mut gpu = Gpu::new();
    let small = random_path(3, 50.0, 50.0);
    // Different sizes, because equal paths would still be different masks.
    let fillers: Vec<Path> = (0..6).map(|i| square_path(1000.0 + i as f32)).collect();
    let wide = square_path(2500.0);
    let picture = |fillers: &[Path], last: Option<&Path>| {
        record(|c| {
            let paint = Paint::solid(BLUE).with_alpha(0.1);
            for path in fillers {
                c.draw_path(path, &paint);
            }
            // Clips always have a single mask, however large.
            if let Some(path) = last {
                c.with_save(|c| {
                    c.clip_path(path);
                    c.draw_rect(Rect::from_ltrb(0.0, 0.0, 2500.0, 60.0), &paint);
                });
            }
            c.draw_path(&small, &Paint::solid(Color::BLACK));
        })
    };
    let steps = [
        ("one page", picture(&[], None), 1),
        ("more pages", picture(&fillers, None), 6),
        ("larger pages", picture(&[], Some(&wide)), 1),
        ("all of it", picture(&fillers, Some(&wide)), 0),
    ];
    for (name, picture, new_masks) in steps {
        let image = gpu.render(&picture, 2500, 60, Color::WHITE);
        let expected = pwart_raster::render(&picture, 2500, 60, Some(Color::WHITE));
        assert_images_match(name, &expected, &image, CPU_GPU);
        assert_eq!(gpu.renderer.stats().masks_rasterized, new_masks, "{name}");
    }
}

/// Packs solid squares tightly and draws them far apart: any bleeding from a
/// neighbor would show up around them.
#[test]
fn atlas_neighbors_do_not_bleed() {
    let mut gpu = Gpu::new();
    let paths: Vec<Path> = (1..=30).map(|i| square_path(i as f32 / 2.0)).collect();
    let picture = record(|c| {
        for (i, path) in paths.iter().enumerate() {
            c.with_save(|c| {
                let (x, y) = ((i % 6) as f32 * 20.0, (i / 6) as f32 * 20.0);
                c.concat(Affine::translate(x + 2.0, y + 2.0));
                c.draw_path(path, &Paint::solid(Color::BLACK));
            });
        }
    });
    let image = gpu.render(&picture, 120, 100, Color::WHITE);
    for y in 0..100_u32 {
        for x in 0..120_u32 {
            let size = (y / 20 * 6 + x / 20 + 1).div_ceil(2);
            let is_inside = |v: u32| (2..2 + size).contains(&(v % 20));
            if !is_inside(x) || !is_inside(y) {
                assert_eq!(image.pixel(x, y), [255; 4], "at ({x}, {y})");
            }
        }
    }
}

#[test]
fn a_failed_frame_does_not_leave_empty_masks_behind() {
    let mut gpu = Gpu::new();
    let path = square_path(20.0);
    let max = gpu.backend.capabilities().max_texture_size;
    let too_wide = Image::from_rgba8(
        max + 1,
        1,
        vec![255; (max as usize + 1) * 4],
        AlphaType::Premultiplied,
    );
    let bad = record(|c| {
        c.draw_path(&path, &Paint::solid(BLUE));
        c.draw_rect(
            Rect::from_ltrb(0.0, 0.0, 50.0, 50.0),
            &Paint::new(Shader::image(too_wide.unwrap())),
        );
    });
    let target = Offscreen::new(&gpu.backend, 100, 50).unwrap();
    let result = gpu.renderer.render(&bad, target.texture(), None);
    assert!(matches!(result, Err(Error::InvalidSize { .. })));

    let good = record(|c| c.draw_path(&path, &Paint::solid(BLUE)));
    let image = gpu.render(&good, 100, 50, Color::WHITE);
    assert_eq!(image.pixel(10, 10), [0, 0, 255, 255]);
}

#[test]
fn strange_input_never_panics() {
    let mut gpu = Gpu::new();
    for seed in 0..300 {
        gpu.render(&strange_picture(seed), 4, 4, Color::WHITE);
    }
}

/// Dozens of commands on top of each other. Modes like `Overlay` double whatever
/// difference is there already. In a thousand pictures, 45 pixels were off by 3 or
/// 4, and none by more.
const RANDOM: Tolerance = Tolerance {
    channel: 4,
    outliers: 0,
};

/// Measured below; see docs/testing.md.
const CPU_GPU: Tolerance = Tolerance {
    channel: 2,
    outliers: 0,
};

/// The GPU is still busy with the first frames when the data of the next ones is
/// written. None of them may see the data of another.
#[test]
fn frames_in_a_row_do_not_disturb_each_other() {
    let mut gpu = Gpu::new();
    let (width, height) = (1024, 1024);
    let color = |i: usize| Color::new(i as f32 / 8.0, 1.0 - i as f32 / 8.0, 0.5, 1.0);
    let frames: Vec<_> = (0..8)
        .map(|i| {
            let picture = record(|c| {
                // Keeps the GPU busy for a while.
                for _ in 0..200 {
                    let area = Rect::from_ltrb(0.0, 0.0, 1024.0, 1024.0);
                    c.draw_rect(area, &Paint::solid(color(i)));
                }
            });
            let target = Offscreen::new(&gpu.backend, width, height).unwrap();
            let clear = Some(Color::WHITE);
            gpu.renderer.render(&picture, target.texture(), clear).unwrap();
            target
        })
        .collect();
    for (i, target) in frames.iter().enumerate() {
        let expected = color(i).premultiplied().map(|v| (v * 255.0).round() as i32);
        let image = target.read().unwrap();
        for pixel in image.pixels() {
            for (value, expected) in pixel.iter().zip(expected) {
                assert!((i32::from(*value) - expected).abs() <= 1, "frame {i}: {pixel:?}");
            }
        }
    }
}

/// Blurs switch to a smaller copy at certain sizes. Thin lines and sharp corners at
/// uneven places show any difference there.
#[test]
fn blurs_of_every_size_match_the_cpu() {
    let mut gpu = Gpu::new();
    for sigma in [
        0.7, 1.5, 2.4, 2.51, 2.8, 3.3, 4.1, 5.05, 6.5, 9.0, 10.1, 14.0, 21.0, 45.0,
    ] {
        let picture = record(|c| {
            let blur = LayerPaint::new().with_filter(Filter::Blur(sigma));
            c.with_layer(None, &blur, |c| {
                let paint = Paint::solid(Color::BLACK);
                for i in 0..12 {
                    let x = 7.0 + 13.0 * i as f32;
                    c.draw_rect(Rect::from_xywh(x, 5.0, 1.0, 40.0), &paint);
                    c.draw_rect(Rect::from_xywh(x, 60.0 + i as f32, 9.0, 20.0), &paint);
                }
            });
        });
        let actual = gpu.render(&picture, 180, 110, Color::WHITE);
        let expected = pwart_raster::render(&picture, 180, 110, Some(Color::WHITE));
        assert_images_match(&format!("blur-{sigma}"), &expected, &actual, CPU_GPU);
    }
}
