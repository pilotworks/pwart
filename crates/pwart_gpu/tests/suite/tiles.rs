// Tiles must look exactly like drawing directly. These tests need a GPU adapter.

use pwart_core::{
    Affine, BlendMode, Canvas, Color, Filter, LayerPaint, Matrix4, Op, Paint, Picture, Pixmap, Point, RRect,
    Rect,
};
use pwart_gpu::{
    OFFSCREEN_FORMAT, Offscreen, RenderLimits, Renderer, RendererOptions, TileCache, TiledPicture,
};
use pwart_testing::{
    Random, Tolerance, assert_images_match, changed_picture, page::Page, picture_with_rect,
    random_picture, scenes, strange_picture,
};

struct Gpu {
    backend: TestBackend,
    renderer: Renderer<TestBackend>,
}

impl Gpu {
    fn new() -> Self {
        let backend = backend();
        let options = RendererOptions {
            target_format: OFFSCREEN_FORMAT,
        };
        let renderer = Renderer::new(backend.clone(), options).unwrap();
        Self { backend, renderer }
    }

    /// Draws the whole picture without tiles.
    fn direct(&mut self, picture: &Picture, width: u32, height: u32) -> Pixmap {
        let target = Offscreen::new(&self.backend, width, height).unwrap();
        let clear = Some(scenes::BACKGROUND);
        self.renderer.render(picture, target.texture(), clear).unwrap();
        target.read().unwrap()
    }

    /// What a window of the given size shows at a scroll position.
    fn tiled(
        &mut self,
        cache: &mut TileCache<TestBackend>,
        picture: &Picture,
        (width, height): (u32, u32),
        (x, y): (i32, i32),
    ) -> Pixmap {
        let target = Offscreen::new(&self.backend, width, height).unwrap();
        let content = TiledPicture {
            picture,
            area: Rect::from_ltrb(0.0, 0.0, width as f32, height as f32),
            origin: Point::new(-x as f32, -y as f32),
            background: scenes::BACKGROUND,
        };
        // Pictures can cut holes into their background, through which one sees this.
        let clear = Some(Color::TRANSPARENT);
        let renderer = &mut self.renderer;
        renderer
            .render_tiled(cache, &content, target.texture(), clear)
            .unwrap();
        target.read().unwrap()
    }
}

/// The part of an image that a window would show.
fn window(image: &Pixmap, (width, height): (u32, u32), (left, top): (i32, i32)) -> Pixmap {
    let mut part = Pixmap::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let pixel = image.pixel(x + left as u32, y + top as u32);
            part.pixels_mut()[(y * width + x) as usize] = pixel;
        }
    }
    part
}

#[test]
fn scenes_look_the_same_on_tiles() {
    let mut gpu = Gpu::new();
    // Tiles meet in the middle of the picture.
    let root = Affine::scale(2.5, 2.5).then(Affine::translate(12.0, 9.0));
    let size = (1024, 768);
    for scene in scenes::ALL {
        let picture = scene.picture(root);
        let direct = gpu.direct(&picture, size.0, size.1);
        let tiled = gpu.tiled(&mut TileCache::new(), &picture, size, (0, 0));
        let name = format!("tiles-{}", scene.name);
        assert_images_match(&name, &direct, &tiled, Tolerance::EXACT);
    }
}

/// Changes one command at a time and scrolls around. Whatever the cache keeps must
/// be right.
#[test]
fn random_changes_are_never_missed() {
    let mut gpu = Gpu::new();
    let (width, height) = (1200, 900);
    let view = (700, 500);
    let mut compared = 0;
    for seed in 0..12 {
        let mut random = Random::new(seed);
        let mut cache = TileCache::new();
        for step in 0..12 {
            let changed = (step > 0).then(|| (random.next_u64() % 30) as usize);
            let picture = changed_picture(seed, changed, width as f32, height as f32, 30);
            let position = (
                random.range(0.0, (width - view.0) as f32) as i32,
                random.range(0.0, (height - view.1) as f32) as i32,
            );
            let tiled = gpu.tiled(&mut cache, &picture, view, position);
            let name = format!("tiles-random-{seed}-{step}");
            let fresh = gpu.tiled(&mut TileCache::new(), &picture, view, position);
            assert_images_match(&name, &fresh, &tiled, Tolerance::EXACT);
            // Backdrop filters see more than what is on the target.
            let is_glass = |op: &Op| matches!(op, Op::FilterBackdrop { .. });
            if !picture.ops().iter().any(is_glass) {
                let direct = gpu.direct(&picture, width, height);
                let expected = window(&direct, view, position);
                assert_images_match(&name, &expected, &tiled, Tolerance::EXACT);
                compared += 1;
            }
        }
    }
    assert!(compared > 20, "only {compared} pictures without glass");
}

/// Where something is in such a layer says little about where it is on screen.
#[test]
fn changes_inside_of_layers_in_space_are_drawn() {
    let mut gpu = Gpu::new();
    let mut cache = TileCache::new();
    let size = (900, 700);
    let turn = Matrix4::rotate_y(0.8).then(Matrix4::perspective(600.0));
    let picture = |step: usize, turn: Matrix4| {
        let mut canvas = Canvas::new(Rect::default());
        canvas.concat(Affine::translate(550.0, 400.0));
        let bounds = Rect::from_ltrb(-250.0, -200.0, 250.0, 200.0);
        canvas.with_layer_3d(bounds, &turn, &LayerPaint::new(), |canvas| {
            canvas.draw_rect(bounds, &Paint::fill(Color::WHITE));
            let mark = Rect::from_xywh(-240.0 + 90.0 * step as f32, -150.0, 40.0, 60.0);
            canvas.draw_rect(mark, &Paint::fill(Color::BLACK));
        });
        canvas.finish()
    };
    for step in 0..6 {
        // The last one turns everything.
        let turn = if step == 5 { Matrix4::rotate_x(0.5).then(turn) } else { turn };
        let picture = picture(step, turn);
        let tiled = gpu.tiled(&mut cache, &picture, size, (0, 0));
        let direct = gpu.direct(&picture, size.0, size.1);
        assert_images_match("tiles-3d", &direct, &tiled, Tolerance::EXACT);
    }
}

#[test]
fn a_blinking_cursor_draws_only_its_own_area() {
    let mut gpu = Gpu::new();
    let mut cache = TileCache::new();
    let page = |cursor| Page {
        cards: 30,
        scale: 1.0,
        cursor,
    };
    let size = (1512, 900);
    gpu.tiled(&mut cache, &page(false).picture(), size, (0, 0));
    for cursor in [true, false, true] {
        let picture = page(cursor).picture();
        let tiled = gpu.tiled(&mut cache, &picture, size, (0, 0));
        let stats = cache.stats();
        assert_eq!(stats.drawn, 1);
        // The cursor has 2 x 22 pixels.
        assert!(stats.pixels_drawn <= 8 * 28, "{stats:?}");
        let direct = gpu.direct(&picture, size.0, size.1);
        assert_images_match("cursor", &direct, &tiled, Tolerance::EXACT);
    }
    gpu.tiled(&mut cache, &page(true).picture(), size, (0, 0));
    assert_eq!(cache.stats().pixels_drawn, 0);
}

#[test]
fn a_page_looks_the_same_at_every_position() {
    let mut gpu = Gpu::new();
    let mut cache = TileCache::new();
    let page = Page {
        cards: 18,
        scale: 1.0,
        cursor: false,
    };
    let picture = page.picture();
    let direct = gpu.direct(&picture, 1512, page.height() as u32);
    let size = (1000, 600);
    for position in [(0, 0), (0, 100), (300, 900), (511, 1024), (0, 1590), (0, 0)] {
        let tiled = gpu.tiled(&mut cache, &picture, size, position);
        let expected = window(&direct, size, position);
        assert_images_match("page", &expected, &tiled, Tolerance::EXACT);
    }
}

#[test]
fn only_the_given_area_is_changed() {
    let mut gpu = Gpu::new();
    let mut canvas = Canvas::new(Rect::default());
    canvas.draw_rect(
        Rect::from_ltrb(0.0, 0.0, 500.0, 500.0),
        &Paint::fill(Color::BLACK),
    );
    let picture = canvas.finish();
    let target = Offscreen::new(&gpu.backend, 100, 60).unwrap();
    let mut content = TiledPicture {
        picture: &picture,
        area: Rect::from_ltrb(10.0, 20.0, 50.0, 40.0),
        origin: Point::new(30.0, 0.0),
        background: Color::new(1.0, 0.0, 0.0, 1.0),
    };
    let mut cache = TileCache::new();
    let mut draw = |content: &TiledPicture<'_>| {
        let (view, clear) = (target.texture(), Some(Color::WHITE));
        gpu.renderer
            .render_tiled(&mut cache, content, view, clear)
            .unwrap();
        target.read().unwrap()
    };
    let image = draw(&content);
    for y in 0..60 {
        for x in 0..100 {
            let is_inside = (10..50).contains(&x) && (20..40).contains(&y);
            let expected = match (is_inside, x >= 30) {
                (true, true) => [0, 0, 0, 255],
                (true, false) => [255, 0, 0, 255],
                _ => [255; 4],
            };
            assert_eq!(image.pixel(x, y), expected, "at ({x}, {y})");
        }
    }
    // Nothing visible, nothing changed, and no panic.
    for bad in [f32::NAN, f32::INFINITY, -1e30, 1e30] {
        content.origin = Point::new(bad, bad);
        draw(&content);
        content.area = Rect::from_ltrb(bad, 0.0, bad, 10.0);
        let image = draw(&content);
        assert!(image.pixels().iter().all(|p| *p == [255; 4]));
        content.area = Rect::from_ltrb(10.0, 20.0, 50.0, 40.0);
    }
}

/// Glass that is partly out of view reads what is there, so it does not change
/// while scrolling.
#[test]
fn glass_across_tiles_has_no_seams() {
    let mut gpu = Gpu::new();
    let glass = RRect::uniform(Rect::from_ltrb(50.0, 80.0, 1100.0, 700.0), 40.0);
    let mut canvas = Canvas::new(Rect::default());
    for i in 0..40 {
        let rect = Rect::from_xywh(30.0 * i as f32, 0.0, 15.0, 900.0);
        canvas.draw_rect(rect, &Paint::fill(Color::BLACK));
    }
    canvas.filter_backdrop(&glass, &[Filter::Blur(24.0)]);
    let multiply = LayerPaint::new().with_blend(BlendMode::Multiply);
    canvas.with_layer(None, &multiply, |c| {
        c.draw_rect(
            Rect::from_ltrb(400.0, 400.0, 900.0, 600.0),
            &Paint::fill(Color::new(0.2, 0.9, 0.4, 1.0)),
        );
    });
    let picture = canvas.finish();
    let direct = gpu.direct(&picture, 1200, 900);
    for position in [(0, 0), (300, 200), (500, 10)] {
        let size = (700, 600);
        let tiled = gpu.tiled(&mut TileCache::new(), &picture, size, position);
        let expected = window(&direct, size, position);
        assert_images_match("glass", &expected, &tiled, Tolerance::EXACT);
    }
}

/// Another renderer must not get to see textures of the first one.
#[test]
fn caches_survive_a_change_of_the_renderer() {
    let picture = random_picture(3, 600.0, 400.0, 40);
    let mut cache = TileCache::new();
    let size = (600, 400);
    let first = Gpu::new().tiled(&mut cache, &picture, size, (0, 0));
    let second = Gpu::new().tiled(&mut cache, &picture, size, (0, 0));
    assert_images_match("renderers", &first, &second, Tolerance::EXACT);
}

/// Only a small part of a tile is drawn again after a small change. Filters must give
/// the same result there, although much less of their input is drawn.
#[test]
fn the_size_of_a_change_does_not_matter() {
    let mut gpu = Gpu::new();
    let (width, height) = (600, 450);
    let (w, h) = (width as f32, height as f32);
    for seed in 0..20 {
        let picture = random_picture(seed, w, h, 25);
        let all = gpu.tiled(&mut TileCache::new(), &picture, (width, height), (0, 0));
        let mut random = Random::new(seed);
        let mut cache = TileCache::new();
        for _ in 0..4 {
            let position = [random.range(0.0, w), random.range(0.0, h)];
            let size = [random.range(5.0, 200.0), random.range(5.0, 200.0)];
            let rect = Rect::from_xywh(position[0], position[1], size[0], size[1]);
            let other = picture_with_rect(seed, w, h, 25, rect);
            gpu.tiled(&mut cache, &other, (width, height), (0, 0));
            let part = gpu.tiled(&mut cache, &picture, (width, height), (0, 0));
            assert_images_match("tiles-part", &all, &part, Tolerance::EXACT);
        }
    }
}

/// Tiles from a frame that had to leave something out are completed later.
#[test]
fn postponed_paths_appear_on_tiles_later() {
    let mut gpu = Gpu::new();
    let page = Page {
        cards: 3,
        scale: 1.0,
        cursor: false,
    };
    let (picture, size) = (page.picture(), (1512, 400));
    let expected = gpu.direct(&picture, size.0, size.1);
    let mut gpu = Gpu::new();
    gpu.renderer.set_limits(RenderLimits {
        path_steps: 60_000,
        ..Default::default()
    });
    let mut cache = TileCache::new();
    let mut frames = 0;
    loop {
        let image = gpu.tiled(&mut cache, &picture, size, (0, 0));
        frames += 1;
        if gpu.renderer.stats().postponed == 0 {
            assert_images_match("postponed", &expected, &image, Tolerance::EXACT);
            break;
        }
        assert!(frames < 100, "never finished");
    }
    assert!(frames > 2, "the limit had no effect");
    gpu.tiled(&mut cache, &picture, size, (0, 0));
    assert_eq!(cache.stats().drawn, 0);
}

#[test]
fn strange_pictures_never_panic_on_tiles() {
    let mut gpu = Gpu::new();
    let mut cache = TileCache::new();
    for seed in 0..200 {
        let position = (seed as i32 * 37 % 600, seed as i32 * -53 % 600);
        gpu.tiled(&mut cache, &strange_picture(seed), (300, 200), position);
    }
}
