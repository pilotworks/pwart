// Included once for every backend, by a module with a function `backend`.

use pwart_core::{
    Affine, AlphaType, BlendMode, Canvas, Image, LayerPaint, Paint, Shader, Stroke,
};
use pwart_testing::{Tolerance, assert_images_match, random_path, random_picture, scenes};

use super::*;
use crate::{OFFSCREEN_FORMAT, Offscreen};

#[test]
fn batching_does_not_change_a_single_pixel() {
    let gpu = backend();
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
    let target = Offscreen::new(&gpu, 200, 150).unwrap();
    let mut saved_draw_calls = 0;
    for seed in 0..100 {
        let picture = random_picture(seed, 200.0, 150.0, 80);
        let mut draw = |merge| {
            renderer.merge_batches = merge;
            renderer
                .render(&picture, target.texture(), Some(Color::WHITE))
                .unwrap();
            let image = target.read().unwrap();
            (image, renderer.stats())
        };
        let (separate, separate_stats) = draw(false);
        let (merged, merged_stats) = draw(true);
        assert_eq!(separate_stats.draw_calls, separate_stats.instances);
        assert_eq!(separate_stats.instances, merged_stats.instances);
        saved_draw_calls += separate_stats.draw_calls - merged_stats.draw_calls;
        let name = format!("batching-seed-{seed}");
        assert_images_match(&name, &separate, &merged, Tolerance::EXACT);
    }
    assert!(saved_draw_calls > 0, "nothing was ever merged");
}

#[test]
fn textures_live_as_long_as_their_image() {
    let gpu = backend();
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
    let target = Offscreen::new(&gpu, 8, 8).unwrap();
    let area = Rect::from_ltrb(0.0, 0.0, 8.0, 8.0);

    let image = Image::from_rgba8(300, 1, vec![255; 1200], AlphaType::Premultiplied).unwrap();
    let mut canvas = Canvas::new(area);
    canvas.draw_rect(area, &Paint::new(Shader::image(image)));
    let picture = canvas.finish();
    for _ in 0..2 {
        renderer.render(&picture, target.texture(), None).unwrap();
        assert_eq!(renderer.shape.cached_images(), 1);
    }
    drop(picture);
    let empty = Canvas::new(area).finish();
    renderer.render(&empty, target.texture(), None).unwrap();
    assert_eq!(renderer.shape.cached_images(), 0);
}

/// Going through a layer must give the same pixels as reading the target.
#[test]
fn unreadable_targets_look_the_same() {
    let gpu = backend();
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
    let target = Offscreen::new(&gpu, scenes::WIDTH, scenes::HEIGHT).unwrap();
    let picture = scenes::find("blend_groups")
        .unwrap()
        .picture(Affine::IDENTITY);
    // Translucent, so the color of the target matters, too.
    let clear = Some(Color::new(0.2, 0.5, 0.9, 0.5));
    let mut draw = |allow| {
        renderer.allow_target_copies = allow;
        renderer.render(&picture, target.texture(), clear).unwrap();
        assert_eq!(renderer.plan.avoids_reading_target(), !allow);
        target.read().unwrap()
    };
    let (direct, indirect) = (draw(true), draw(false));
    assert_images_match("unreadable", &direct, &indirect, Tolerance::EXACT);

    let error = renderer.render(&picture, target.texture(), None);
    assert!(matches!(error, Err(Error::TargetNotReadable)));
}

#[test]
fn layers_share_textures_and_give_them_back() {
    let gpu = backend();
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
    let target = Offscreen::new(&gpu, 200, 200).unwrap();
    let area = Rect::from_ltrb(0.0, 0.0, 200.0, 200.0);
    let half = LayerPaint::new().with_alpha(0.5);
    // Ten groups in a row. Each one has a group inside, which is finished
    // before the next one begins.
    let mut canvas = Canvas::new(area);
    for i in 0..10 {
        let rect = Rect::from_xywh(5.0 * i as f32, 10.0, 30.0, 30.0);
        let paint = Paint::fill(Color::BLACK);
        canvas.with_layer(None, &half, |c| {
            c.draw_rect(rect, &paint);
            c.with_layer(None, &half, |c| {
                c.draw_rect(rect, &paint);
                c.draw_rect(rect, &paint);
            });
        });
    }
    let picture = canvas.finish();
    for _ in 0..3 {
        renderer.render(&picture, target.texture(), None).unwrap();
        // The outer ones are all read by the target. One more for the insides.
        assert_eq!(renderer.shape.layer_textures(), 11);
        assert_eq!(renderer.stats().passes, 21);
    }
    let empty = Canvas::new(area).finish();
    for _ in 0..40 {
        renderer.render(&empty, target.texture(), None).unwrap();
    }
    assert_eq!(renderer.shape.layer_textures(), 0);
}

/// Drawing layers in parts saves memory and changes no pixel.
#[test]
fn little_memory_is_enough_for_many_layers() {
    let gpu = backend();
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
    let target = Offscreen::new(&gpu, 256, 256).unwrap();
    let limited = RenderLimits {
        // Five textures of the size of the target.
        layer_bytes: 5 * 256 * 256 * 4,
        ..Default::default()
    };
    // A row of groups, some of them inside of others, that all cover everything.
    let mut canvas = Canvas::new(Rect::default());
    let half = LayerPaint::new().with_alpha(0.3);
    let multiply = half.clone().with_blend(BlendMode::Multiply);
    let draw = |c: &mut Canvas, i: usize| {
        let color = [Color::BLACK, Color::WHITE, Color::new(1.0, 0.3, 0.1, 1.0)][i % 3];
        for x in [0.0, 100.0] {
            let rect = Rect::from_xywh(x, 5.0 * i as f32, 156.0, 200.0);
            c.draw_rect(rect, &Paint::fill(color));
        }
    };
    for i in 0..50 {
        let paint = if i % 7 == 0 { &multiply } else { &half };
        canvas.with_layer(None, paint, |c| {
            draw(c, i);
            for j in 0..i % 4 {
                c.with_layer(None, &half, |c| draw(c, i + j));
            }
        });
    }
    let picture = canvas.finish();
    for allow_target_copies in [true, false] {
        renderer.allow_target_copies = allow_target_copies;
        let mut draw = |limits| {
            renderer.set_limits(limits);
            let clear = Some(Color::new(0.2, 0.5, 0.9, 0.5));
            renderer.render(&picture, target.texture(), clear).unwrap();
            let image = target.read().unwrap();
            (image, renderer.stats())
        };
        // Before the pool gets to know large textures.
        let (little, little_stats) = draw(limited);
        let (all, all_stats) = draw(RenderLimits::default());
        assert_images_match("parts", &all, &little, Tolerance::EXACT);
        assert_eq!(little_stats.refused, 0);
        assert!(little_stats.passes > all_stats.passes);
    }
    let mut renderer = Renderer::new(
        gpu.clone(),
        RendererOptions {
            target_format: OFFSCREEN_FORMAT,
        },
    )
    .unwrap();
    renderer.set_limits(limited);
    renderer.render(&picture, target.texture(), None).unwrap();
    // The pool may need a little more, because not every texture fits every layer.
    let bytes = renderer.shape.layer_bytes();
    assert!(bytes <= 2 * limited.layer_bytes, "{bytes} bytes");
    renderer.set_limits(RenderLimits::default());
    renderer.render(&picture, target.texture(), None).unwrap();
    assert!(renderer.shape.layer_bytes() > 4 * limited.layer_bytes);
}

#[test]
fn random_pictures_look_the_same_with_little_memory() {
    let gpu = backend();
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
    let target = Offscreen::new(&gpu, 200, 150).unwrap();
    let (mut complete, mut split) = (0, 0);
    for seed in 0..80 {
        let picture = random_picture(seed, 200.0, 150.0, 100);
        let mut draw = |layer_bytes| {
            renderer.set_limits(RenderLimits {
                layer_bytes,
                ..Default::default()
            });
            let clear = Some(Color::WHITE);
            renderer.render(&picture, target.texture(), clear).unwrap();
            let image = target.read().unwrap();
            (image, renderer.stats())
        };
        let (all, all_stats) = draw(1 << 30);
        for layer_bytes in [300_000, 600_000, 1 << 20] {
            let (little, stats) = draw(layer_bytes);
            split += usize::from(stats.passes > all_stats.passes);
            if stats.refused == 0 {
                complete += 1;
                let name = format!("memory-{seed}");
                assert_images_match(&name, &all, &little, Tolerance::EXACT);
            }
        }
    }
    assert!(
        complete > 80 && split > 10,
        "{complete} complete, {split} split"
    );
}

#[test]
fn copies_of_the_target_split_passes() {
    let gpu = backend();
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
    let target = Offscreen::new(&gpu, 200, 200).unwrap();
    let mut passes = |step: f32, blend| {
        let mut canvas = Canvas::new(Rect::from_ltrb(0.0, 0.0, 200.0, 200.0));
        for i in 0..5 {
            let rect = Rect::from_xywh(step * i as f32, 10.0, 20.0, 20.0);
            canvas.draw_rect(rect, &Paint::fill(Color::BLACK).with_blend(blend));
        }
        renderer
            .render(&canvas.finish(), target.texture(), None)
            .unwrap();
        renderer.stats().passes
    };
    assert_eq!(passes(10.0, BlendMode::Plus), 1);
    // Apart from each other, one copy is enough.
    assert_eq!(passes(30.0, BlendMode::Multiply), 2);
    assert_eq!(passes(10.0, BlendMode::Multiply), 6);
}

/// Compute shaders have to agree with the rasterizer of the CPU, for shapes that cross
/// themselves as well.
#[test]
fn computed_paths_match_the_cpu() {
    let gpu = backend();
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
    let target = Offscreen::new(&gpu, 700, 500).unwrap();
    let (mut worst, mut off_by_more, mut computed) = (0, 0, 0);
    for seed in 0..150 {
        let path = random_path(seed, 700.0, 500.0);
        let mut canvas = Canvas::new(Rect::default());
        let mut paint = Paint::fill(Color::BLACK);
        if seed % 3 == 2 {
            paint = paint.with_stroke(Stroke::new(3.0 + seed as f32 / 10.0));
        }
        canvas.concat(Affine::translate(0.3, 0.7));
        canvas.draw_path(&path, &paint);
        let picture = canvas.finish();
        let mut draw = |method| {
            // Makes the renderer forget the mask.
            renderer.caches.masks.slots.reset();
            renderer.set_path_method(method);
            let clear = Some(Color::WHITE);
            renderer.render(&picture, target.texture(), clear).unwrap();
            (target.read().unwrap(), renderer.caches.masks.computed_rows())
        };
        let ((expected, _), (actual, rows)) = (draw(PathMethod::Cpu), draw(PathMethod::Gpu));
        computed += usize::from(rows > 0);
        let pairs = expected.pixels().iter().zip(actual.pixels());
        let differences = pairs.map(|(a, b)| a[0].abs_diff(b[0]));
        let worst_here = differences.clone().max().unwrap();
        off_by_more += differences.filter(|d| *d > 2).count();
        worst = worst.max(worst_here);
    }
    println!("{computed} computed, worst {worst}, {off_by_more} off by more than 2");
    // The rest has too many edges in one place.
    assert!(computed > 100, "only {computed} were computed");
    // Pixels where the path crosses itself are measured with samples.
    assert!(worst <= 4 && off_by_more <= 10, "{worst}, {off_by_more} pixels");
}

#[test]
fn freed_memory_does_not_change_the_image() {
    let gpu = backend();
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
    renderer.set_path_method(PathMethod::Gpu);
    let target = Offscreen::new(&gpu, scenes::WIDTH, scenes::HEIGHT).unwrap();
    for name in ["card", "text_emoji", "blend_groups", "filter_backdrop", "image_large"] {
        let scene = scenes::find(name).unwrap_or_else(|| panic!("no scene {name}"));
        let picture = scene.picture(Affine::IDENTITY);
        let mut draw = || {
            let clear = Some(scenes::BACKGROUND);
            renderer.render(&picture, target.texture(), clear).unwrap();
            target.read().unwrap()
        };
        let before = draw();
        renderer.free_memory();
        assert_eq!(renderer.shape.layer_bytes(), 0);
        let mut draw = || {
            let clear = Some(scenes::BACKGROUND);
            renderer.render(&picture, target.texture(), clear).unwrap();
            target.read().unwrap()
        };
        assert_images_match("freed-memory", &before, &draw(), Tolerance::EXACT);
    }
}

/// Thousands of full screens on top of each other, some with expensive filters.
#[test]
fn endless_work_for_the_gpu_is_refused() {
    let gpu = backend();
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
    let target = Offscreen::new(&gpu, 64, 64).unwrap();
    let screen = Rect::from_ltrb(0.0, 0.0, 64.0, 64.0);
    renderer.set_limits(RenderLimits {
        pixels: 100 * 64 * 64,
        ..Default::default()
    });
    let mut canvas = Canvas::new(screen);
    for _ in 0..1000 {
        canvas.draw_rect(screen, &Paint::fill(Color::BLACK));
    }
    let blur = LayerPaint::new().with_filter(pwart_core::Filter::Blur(5.0));
    canvas.with_layer(None, &blur, |canvas| {
        canvas.draw_rect(screen, &Paint::fill(Color::BLACK));
    });
    let picture = canvas.finish();
    renderer
        .render(&picture, target.texture(), Some(Color::WHITE))
        .unwrap();
    let stats = renderer.stats();
    assert_eq!((stats.instances, stats.passes), (100, 1));
    // The content of the layer has no room either.
    assert_eq!(stats.refused, 901);
    // What is drawn is still right.
    assert_eq!(target.read().unwrap().pixels()[0], [0, 0, 0, 255]);
}

/// Every operation, with random arguments, in a row of pixels. Both renderers have their
/// own version of each.
#[test]
fn program_operations_match_the_cpu() {
    let gpu = backend();
    let options = RendererOptions {
        target_format: OFFSCREEN_FORMAT,
    };
    let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
    let target = Offscreen::new(&gpu, 64, 64).unwrap();
    let expressions = [
        "a + b", "a - b", "a * b", "a / b", "a % b", "min(a, b)", "max(a, b)", "abs(a)", "sign(a)",
        "floor(a)", "ceil(a)", "fract(a)", "sqrt(a)", "exp(a)", "log(a)", "sin(a)", "cos(a)",
        "pow(a, b)", "atan2(a, b)", "step(a, b)", "clamp(a, b, b + 1)", "mix(a, b, 0.3)",
        "smoothstep(a, b, 0.4)", "vec3(dot(a, b))", "vec3(dot(a.xy, b.yz))", "vec3(length(a))",
        "vec3(distance(a.x, b.y))", "normalize(a)", "select(a, b, a.x < b.x && a.y >= b.y)",
        "select(a, b, !(a.x == b.x) || a.y != 0)", "vec3(b.zx, a.y)", "atan2(a - a, b - b)",
        "texture(a.xy * 3).rgb", "a / 0", "vec3(a.x / (b.x - b.x))",
    ];
    for expression in expressions {
        // The sine brings everything between 0 and 1, whatever its size.
        let source = format!(
            "let a = vec3(p.x * 0.13 - 4, p.y * 0.11 - 3, (p.x + p.y) * 0.05 - 2);
             let b = vec3(p.y * 0.09 - 2.5, p.x * 0.07 - 1.9, (p.x - p.y) * 0.06 + 0.3);
             let c = {expression};
             return vec4(0.5 + 0.5 * sin(clamp(c, -100, 100)), 1);"
        );
        let program = pwart_core::Program::new(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
        let shader = Shader::Program {
            program,
            params: [].into(),
            image: Some(scenes::test_image()),
        };
        let mut canvas = Canvas::new(Rect::default());
        let screen = Rect::from_ltrb(0.0, 0.0, 64.0, 64.0);
        canvas.draw_rect(screen, &Paint::new(shader));
        let picture = canvas.finish();
        let expected = pwart_raster::render(&picture, 64, 64, None);
        renderer
            .render(&picture, target.texture(), Some(Color::new(0.0, 0.0, 0.0, 0.0)))
            .unwrap();
        // A few pixels may lie exactly where a value jumps.
        let tolerance = Tolerance {
            channel: 2,
            outliers: 40,
        };
        let actual = target.read().unwrap();
        let name = format!("program {}", expression.replace(['/', '*'], "_"));
        assert_images_match(&name, &expected, &actual, tolerance);
    }
}

/// Everything on a target for wide color. Differences are in steps of 1/255, as elsewhere.
#[test]
fn wide_targets_match_the_cpu() {
    let gpu = backend();
    let options = RendererOptions {
        target_format: TextureFormat::Rgba16Float,
    };
    let mut renderer = Renderer::new(gpu.clone(), options).unwrap();
    let (width, height) = (scenes::WIDTH, scenes::HEIGHT);
    let target = Offscreen::new_wide(&gpu, width, height).unwrap();
    let mut has_wide_colors = false;
    for scene in scenes::ALL {
        let picture = scene.picture(Affine::IDENTITY);
        let clear = Some(scenes::BACKGROUND);
        renderer.render(&picture, target.texture(), clear).unwrap();
        let actual = target.read_wide().unwrap();
        let expected = pwart_raster::render_wide(&picture, width, height, clear);
        let difference = |(a, b): (&[f32; 4], &[f32; 4])| {
            let channels = a.iter().zip(b).map(|(a, b)| (a - b).abs() * 255.0);
            channels.fold(0.0, f32::max)
        };
        let mut differences: Vec<f32> = actual.iter().zip(&expected).map(difference).collect();
        differences.sort_by(f32::total_cmp);
        let worst = differences[differences.len() - 41];
        println!("{}: {worst}", scene.name);
        has_wide_colors |= actual.iter().flatten().any(|v| *v > 1.5);
        assert!(worst <= 3.0, "{}: {worst}", scene.name);
    }
    assert!(has_wide_colors);
}
