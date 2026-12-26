use pwart_core::{
    Affine, AlphaType, BlendMode, BoxShadow, Canvas, Cap, Color, ColorStop, DropShadow, FillRule,
    Filter, Image, Join, LayerPaint, Matrix4, Paint, Path, PathBuilder, PathOp, Picture, Point,
    Program, RRect, Radius, Rect, Sampling, Shader, Stroke, TileMode,
};
use pwart_gpu::{PathMethod, RenderLimits, Renderer, RendererOptions, TileCache, TiledPicture};
use pwart_hal::TextureFormat;
use pwart_testing::{CheckingBackend, fonts, scenes::test_image};
use pwart_text::{FontFace, ShapeOptions};

use crate::bytes::Bytes;

pub struct Target {
    pub name: &'static str,
    /// Panics if something is wrong.
    pub run: fn(&[u8]),
    /// Input to begin with.
    pub seeds: fn() -> Vec<Vec<u8>>,
    pub max_size: usize,
    /// In seconds. Generous, as other programs may be busy.
    pub max_time: u64,
}

pub const ALL: &[Target] = &[
    Target {
        name: "path",
        run: path,
        seeds: Vec::new,
        max_size: 512,
        max_time: 5,
    },
    Target {
        name: "path_ops",
        run: path_ops,
        seeds: Vec::new,
        max_size: 512,
        max_time: 5,
    },
    Target {
        name: "program",
        run: program,
        seeds: program_seeds,
        max_size: 1024,
        max_time: 5,
    },
    Target {
        name: "canvas",
        run: canvas,
        seeds: Vec::new,
        max_size: 1024,
        max_time: 5,
    },
    Target {
        name: "reference",
        run: reference,
        seeds: Vec::new,
        max_size: 1024,
        max_time: 60,
    },
    Target {
        name: "font",
        run: font,
        seeds: font_seeds,
        max_size: 1 << 16,
        max_time: 5,
    },
];

const SIZE: u32 = 48;

/// Fills and strokes, as masks from the CPU and as edges for the compute shader.
fn path(data: &[u8]) {
    let mut bytes = Bytes::new(data);
    let transform = read_transform(&mut bytes);
    let stroke = read_stroke(&mut bytes);
    let path = read_path(&mut bytes, 100);
    let mut canvas = Canvas::new();
    canvas.concat(transform);
    canvas.draw_path(&path, &Paint::solid(Color::BLACK));
    canvas.draw_path(&path, &Paint::solid(Color::WHITE).with_stroke(stroke));
    draw(&canvas.finish());
}

fn program_seeds() -> Vec<Vec<u8>> {
    let names = "abs sign floor ceil fract sqrt exp log sin cos min max pow step atan2 clamp mix \
                 smoothstep dot length distance normalize select texture vec2 vec3 vec4";
    let sources = [
        "param a; param b: vec2; let c = mix(p, b, a); return vec4(c.yx, a, 1);",
        "let r = length(p) % 7; return vec4(select(r / 9, 1, r > 3 && !(r == 5)));",
        "return texture(p * 1.5e-1).bgra; // comment",
        names,
    ];
    sources.map(|source| source.as_bytes().to_vec()).into()
}

/// Whatever compiles can be run, on both.
fn program(data: &[u8]) {
    let source = String::from_utf8_lossy(data);
    let Ok(program) = Program::new(&source) else {
        return;
    };
    let params = (0..program.param_count()).map(|i| i as f32 - 1.5).collect();
    let shader = Shader::Program {
        program,
        params,
        image: Some(test_image()),
    };
    let mut canvas = Canvas::new();
    canvas.draw_rect(Rect::from_ltrb(0.0, 0.0, 9.0, 9.0), &Paint::new(shader));
    let picture = canvas.finish();
    pwart_raster::render(&picture, 9, 9, None);
    draw(&picture);
}

/// Combines paths, and then the results. A result that is not finite would be a mistake.
fn path_ops(data: &[u8]) {
    let mut bytes = Bytes::new(data);
    let ops = [
        PathOp::Union,
        PathOp::Intersect,
        PathOp::Difference,
        PathOp::Xor,
    ];
    let mut result = read_path(&mut bytes, 30);
    for _ in 0..3 {
        let next = read_path(&mut bytes, 30);
        let Ok(combined) = result.combine(&next, bytes.pick(&ops)) else {
            return;
        };
        assert!(combined.is_finite());
        result = combined;
    }
}

/// All kinds of commands with the GPU renderer.
fn canvas(data: &[u8]) {
    draw(&read_picture(&mut Bytes::new(data)));
}

/// The same with the CPU renderer. That one is exact but slow, and has no limits, so
/// everything is smaller.
fn reference(data: &[u8]) {
    let mut bytes = Bytes::new(data);
    // Either transforms that enlarge, or blurs. Large blurs would take minutes.
    if bytes.below(2) == 0 {
        bytes.has_small_blurs = true;
    } else {
        bytes.has_no_blurs = true;
    }
    pwart_raster::render(&read_picture(&mut bytes), 12, 12, Some(Color::WHITE));
}

fn read_picture(bytes: &mut Bytes<'_>) -> Picture {
    let mut canvas = Canvas::new();
    let mut depth = 0;
    for _ in 0..40 {
        if bytes.is_empty() {
            break;
        }
        draw_something(&mut canvas, &mut depth, bytes);
    }
    canvas.finish()
}

/// The renderer has no GPU to draw with, but does everything that happens on the CPU, and
/// its commands are checked.
fn draw(picture: &Picture) {
    let gpu = CheckingBackend::default();
    let options = RendererOptions::new(TextureFormat::Rgba8Unorm);
    let mut renderer = Renderer::new(gpu.clone(), options).expect("a valid format");
    // Tries more input in the same time. The limits work the same way at any size.
    renderer.set_limits(RenderLimits {
        path_steps: 100_000,
        ..RenderLimits::default()
    });
    let target = gpu.target(SIZE, SIZE);
    for method in [PathMethod::Cpu, PathMethod::Gpu] {
        renderer.set_path_method(method);
        // Errors are fine, as long as there is no panic.
        let _ = renderer.render(picture, &target, Some(Color::WHITE));
    }
    let mut cache = TileCache::new();
    for offset in [0.0, 13.0] {
        let content = TiledPicture {
            picture,
            area: Rect::from_ltrb(0.0, 0.0, SIZE as f32, SIZE as f32),
            origin: Point::new(-offset, offset),
            background: Color::WHITE,
        };
        let _ = renderer.render_tiled(&mut cache, &content, &target, None);
    }
}

fn read_point(bytes: &mut Bytes<'_>) -> Point {
    Point::new(bytes.number(), bytes.number())
}

fn read_rect(bytes: &mut Bytes<'_>) -> Rect {
    let (a, b) = (read_point(bytes), read_point(bytes));
    Rect::from_ltrb(a.x, a.y, b.x, b.y)
}

fn read_rrect(bytes: &mut Bytes<'_>) -> RRect {
    let rect = read_rect(bytes);
    if bytes.below(2) == 0 {
        return RRect::uniform(rect, bytes.number());
    }
    RRect::new(
        rect,
        [(); 4].map(|()| Radius::new(bytes.number(), bytes.number())),
    )
}

fn read_color(bytes: &mut Bytes<'_>) -> Color {
    let channel = |bytes: &mut Bytes<'_>| f32::from(bytes.byte()) / 200.0;
    Color::new(
        channel(bytes),
        channel(bytes),
        channel(bytes),
        channel(bytes),
    )
}

fn read_transform(bytes: &mut Bytes<'_>) -> Affine {
    let kinds = if bytes.has_small_blurs { 3 } else { 5 };
    match bytes.below(kinds) {
        0 => Affine::IDENTITY,
        1 => Affine::translate(bytes.number(), bytes.number()),
        2 => Affine::rotate(bytes.number()),
        3 => Affine::scale(bytes.number() / 16.0, bytes.number() / 16.0),
        _ => {
            let v = [(); 6].map(|()| bytes.number());
            Affine::new(v[0], v[1], v[2], v[3], v[4], v[5])
        }
    }
}

fn read_path(bytes: &mut Bytes<'_>, max_elements: usize) -> Path {
    let mut builder = PathBuilder::new();
    let fill_rule = bytes.pick(&[FillRule::NonZero, FillRule::EvenOdd]);
    for _ in 0..bytes.below(max_elements) {
        match bytes.below(8) {
            0 => builder.move_to(read_point(bytes)),
            1 | 2 => builder.line_to(read_point(bytes)),
            3 => builder.quad_to(read_point(bytes), read_point(bytes)),
            4 => builder.cubic_to(read_point(bytes), read_point(bytes), read_point(bytes)),
            5 => builder.close(),
            6 => builder.add_rect(read_rect(bytes)),
            _ => builder.add_rrect(&read_rrect(bytes)),
        };
    }
    builder.finish(fill_rule)
}

fn read_stroke(bytes: &mut Bytes<'_>) -> Stroke {
    let mut stroke = Stroke::new(bytes.number())
        .with_join(bytes.pick(&[Join::Miter, Join::Round, Join::Bevel]))
        .with_cap(bytes.pick(&[Cap::Butt, Cap::Round, Cap::Square]))
        .with_miter_limit(bytes.number());
    let lengths: Vec<f32> = (0..bytes.below(5)).map(|_| bytes.number()).collect();
    if !lengths.is_empty() {
        stroke = stroke.with_dash(&lengths, bytes.number());
    }
    stroke.fills = bytes.below(4) == 1;
    stroke
}

fn read_shader(bytes: &mut Bytes<'_>) -> Shader {
    let kind = bytes.below(6);
    if kind < 2 {
        return Shader::Solid(read_color(bytes));
    }
    let tiles = [
        TileMode::Clamp,
        TileMode::Repeat,
        TileMode::Mirror,
        TileMode::Decal,
    ];
    let tile = bytes.pick(&tiles);
    if kind == 2 {
        return Shader::Image {
            image: read_image(bytes),
            source: read_rect(bytes),
            transform: read_transform(bytes),
            tile_x: tile,
            tile_y: bytes.pick(&tiles),
            sampling: bytes.pick(&[Sampling::Linear, Sampling::Nearest]),
        };
    }
    let stops = (0..bytes.below(12))
        .map(|_| ColorStop::new(f32::from(bytes.byte()) / 250.0, read_color(bytes)))
        .collect();
    match kind {
        3 if bytes.below(2) == 1 => Shader::TwoCircleGradient {
            start_center: read_point(bytes),
            start_radius: bytes.number(),
            end_center: read_point(bytes),
            end_radius: bytes.number(),
            stops,
            tile,
        },
        3 => Shader::LinearGradient {
            start: read_point(bytes),
            end: read_point(bytes),
            stops,
            tile,
        },
        4 => Shader::RadialGradient {
            center: read_point(bytes),
            radius: Radius::new(bytes.number(), bytes.number()),
            stops,
            tile,
        },
        _ => Shader::ConicGradient {
            center: read_point(bytes),
            start_angle: bytes.number(),
            stops,
        },
    }
}

fn read_image(bytes: &mut Bytes<'_>) -> Image {
    if bytes.below(2) == 0 {
        return test_image();
    }
    let (width, height) = (1 + bytes.below(200), 1 + bytes.below(200));
    let data = vec![bytes.byte(); width * height * 4];
    Image::from_rgba8(
        width as u32,
        height as u32,
        data,
        AlphaType::Unpremultiplied,
    )
    .expect("the size is right")
}

fn read_paint(bytes: &mut Bytes<'_>) -> Paint {
    let mut paint = Paint::new(read_shader(bytes));
    let options = bytes.byte();
    if options & 1 != 0 {
        paint = paint.with_blend(bytes.pick(&BlendMode::ALL));
    }
    if options & 2 != 0 {
        paint = paint.with_alpha(bytes.number());
    }
    if options & 4 != 0 {
        paint = paint.with_stroke(read_stroke(bytes));
    }
    paint
}

fn read_sigma(bytes: &mut Bytes<'_>) -> f32 {
    let sigma = bytes.number();
    if bytes.has_no_blurs {
        0.0
    } else if bytes.has_small_blurs {
        sigma.min(1.0)
    } else {
        sigma
    }
}

fn read_filter(bytes: &mut Bytes<'_>) -> Filter {
    if bytes.has_no_filters {
        // Changes nothing, and is left out.
        return Filter::Blur(0.0);
    }
    match bytes.below(3) {
        0 => Filter::Blur(read_sigma(bytes)),
        1 => Filter::DropShadow(DropShadow {
            offset: read_point(bytes),
            blur_sigma: read_sigma(bytes),
            color: read_color(bytes),
        }),
        _ => Filter::ColorMatrix([(); 20].map(|()| bytes.number())),
    }
}

/// `depth` counts what can be restored. Restoring more is a mistake of the caller, which
/// is reported in debug builds.
fn draw_something(canvas: &mut Canvas, depth: &mut usize, bytes: &mut Bytes<'_>) {
    match bytes.below(17) {
        0 => {
            canvas.save();
            *depth += 1;
        }
        1 if *depth > 0 => {
            canvas.restore();
            *depth -= 1;
        }
        1 => (),
        2 => canvas.concat(read_transform(bytes)),
        3 => canvas.clip_rect(read_rect(bytes)),
        4 => canvas.clip_rrect(&read_rrect(bytes)),
        5 => canvas.clip_path(&read_path(bytes, 8)),
        6 => {
            let bounds = (bytes.below(2) == 1).then(|| read_rect(bytes));
            let mut layer = LayerPaint::new().with_blend(bytes.pick(&BlendMode::ALL));
            for _ in 0..bytes.below(3) {
                layer = layer.with_filter(read_filter(bytes));
            }
            canvas.save_layer(bounds, &layer.with_alpha(bytes.number()));
            *depth += 1;
        }
        7 => canvas.draw_rect(read_rect(bytes), &read_paint(bytes)),
        8 => canvas.draw_rrect(&read_rrect(bytes), &read_paint(bytes)),
        9 => {
            let (outer, inner) = (read_rrect(bytes), read_rrect(bytes));
            canvas.draw_drrect(&outer, &inner, &read_paint(bytes));
        }
        10 => canvas.draw_path(&read_path(bytes, 12), &read_paint(bytes)),
        11 => {
            let (image, source) = (read_image(bytes), read_rect(bytes));
            let sampling = bytes.pick(&[Sampling::Linear, Sampling::Nearest]);
            canvas.draw_image(
                &image,
                source,
                read_rect(bytes),
                sampling,
                &read_paint(bytes),
            );
        }
        12 => {
            let face = bytes.pick(&[fonts::sans(), fonts::emoji(), fonts::color()]);
            let text = bytes.pick(&["pw", "ế", "✌", "\u{f0a05}"]);
            // Bad sizes are fine, but then there may be nothing to draw.
            if let Ok(shaped) = face.shape(text, bytes.number(), &ShapeOptions::default()) {
                canvas.draw_glyphs(&shaped.run, read_point(bytes), &read_paint(bytes));
            }
        }
        13 => canvas.draw_box_shadow(
            &read_rrect(bytes),
            &BoxShadow {
                offset: read_point(bytes),
                blur_sigma: read_sigma(bytes),
                spread: bytes.number(),
                color: read_color(bytes),
                inset: bytes.below(2) == 1,
            },
        ),
        15 => {
            let turn = Matrix4::rotate_x(bytes.number())
                .then(Matrix4::rotate_y(bytes.number()))
                .then(Matrix4::translate(0.0, 0.0, bytes.number()))
                .then(Matrix4::perspective(bytes.number()));
            let mut layer = LayerPaint::new().with_blend(bytes.pick(&BlendMode::ALL));
            // The CPU renderer needs a lot of memory for filters in and on large layers.
            bytes.has_no_filters |= bytes.is_for_reference();
            if bytes.below(2) == 1 {
                layer = layer.with_filter(read_filter(bytes));
            }
            canvas.save_layer_3d(read_rect(bytes), &turn, &layer);
            *depth += 1;
        }
        14 => {
            let filters: Vec<_> = (0..bytes.below(3)).map(|_| read_filter(bytes)).collect();
            canvas.filter_backdrop(&read_rrect(bytes), &filters);
        }
        _ => {
            let mut inner = Canvas::new();
            inner.save_layer(None, &LayerPaint::new().with_alpha(0.5));
            inner.clip_rect(read_rect(bytes));
            inner.draw_rrect(&read_rrect(bytes), &read_paint(bytes));
            canvas.draw_picture(&inner.finish(), read_transform(bytes));
        }
    }
}

fn font_seeds() -> Vec<Vec<u8>> {
    [
        font_test_data::SIMPLE_GLYF,
        font_test_data::NOTO_HANDWRITING_SBIX,
        font_test_data::COLRV0V1,
        font_test_data::COLRV1_NO_CLIPLIST,
        font_test_data::COLR_GRADIENT_RECT,
        font_test_data::VAZIRMATN_VAR,
        font_test_data::CANTARELL_VF_TRIMMED,
        font_test_data::CBDT,
    ]
    .map(<[u8]>::to_vec)
    .into()
}

/// Everything that can be done with a font that may be broken.
fn font(data: &[u8]) {
    let Ok(face) = FontFace::from_bytes(data, 0) else {
        return;
    };
    try_font(&face);
    // The last bytes choose values, so that the fuzzer can change them.
    let value = |index: usize| data.get(data.len().wrapping_sub(index)).copied();
    let values: Vec<_> = face
        .axes()
        .iter()
        .zip(1..9)
        .map(|(axis, index)| {
            let part = f32::from(value(index).unwrap_or(0)) / 255.0;
            (axis.tag, axis.min + (axis.max - axis.min) * part)
        })
        .collect();
    if !values.is_empty() {
        try_font(&face.with_variations(&values));
    }
    if face.palette_count() > 1 {
        try_font(&face.with_palette(u32::from(value(9).unwrap_or(0))));
    }
}

fn try_font(face: &FontFace) {
    let mut canvas = Canvas::new();
    let _ = face.metrics(20.0);
    for text in ["fi Ế1", "سلام", "✌🏽"] {
        face.has_char(text.chars().next().unwrap_or(' '));
        if let Ok(shaped) = face.shape(text, 20.0, &ShapeOptions::default()) {
            let _ = shaped.index_at(text, 9.0);
            let _ = shaped.run.intercepts(1.0, 3.0);
            canvas.draw_glyphs(
                &shaped.run,
                Point::new(2.0, 30.0),
                &Paint::solid(Color::BLACK),
            );
        }
    }
    for glyph in (0..40).chain([u32::from(u16::MAX), u32::MAX]) {
        let _ = face.font().outline(glyph);
        let _ = face.font().picture(glyph, Color::BLACK);
        let _ = face.font().image(glyph, 20.0);
    }
    pwart_raster::render(&canvas.finish(), SIZE, SIZE, None);
}
