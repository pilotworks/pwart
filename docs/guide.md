# Guide

How to draw with pwart, step by step. For the exact meaning of every function, see [API](api.md). All code here is compiled and run by the tests.

Complete programs are in `crates/pwart/examples`:

| Example | Shows |
|---|---|
| `shapes` | Shapes, gradients, lines, clips, transforms |
| `text` | Fonts, line breaks, cursors, selections |
| `effects` | Groups, shadows, blurs, frosted glass, perspective, programs, combined paths |
| `window` | A window with a long list to scroll |

```bash
cargo run -p pwart --example shapes              # writes target/examples/shapes.png
cargo run --release -p pwart --example window
```

## Two steps

A `Canvas` writes down what to draw. The result is a `Picture`, which cannot be changed, can be sent to other threads, and knows nothing about the GPU. A renderer then draws it, as often as needed.

```rust
use pwart::{Canvas, Color, Paint, RRect, Rect};

let mut canvas = Canvas::new();
let shape = RRect::uniform(Rect::from_xywh(10.0, 10.0, 80.0, 40.0), 8.0);
canvas.draw_rrect(&shape, &Paint::solid(Color::from_rgba8(0x25, 0x63, 0xeb, 0xff)));
let picture = canvas.finish();

// The CPU renderer is slow, but needs nothing. Good for a first try, and for tests.
let image = pwart::raster::render(&picture, 100, 60, Some(Color::WHITE));
assert_eq!(image.pixel(50, 30), [0x25, 0x63, 0xeb, 0xff]);
```

Later commands are on top of earlier ones. Y points down, and one unit is one pixel, unless a transform says otherwise.

## Drawing on the GPU

```rust,no_run
# #[cfg(feature = "wgpu")] {
use pwart::{
    Canvas, Color,
    backend::wgpu::WgpuContext,
    gpu::{OFFSCREEN_FORMAT, Offscreen, Renderer, RendererOptions},
};

let gpu = WgpuContext::headless()?.backend();
let mut renderer = Renderer::new(gpu.clone(), RendererOptions::new(OFFSCREEN_FORMAT))?;
let target = Offscreen::new(&gpu, 800, 600)?;

let picture = Canvas::new().finish();
renderer.render(&picture, target.texture(), Some(Color::WHITE))?;
let image = target.read()?;
# }
# Ok::<(), Box<dyn std::error::Error>>(())
```

- **Keep the renderer.** It takes some milliseconds to create and remembers a lot: glyphs, masks of paths, images.
- To draw into a window, make a texture of pwart from that of the window: `WgpuTexture::from` or `MetalTexture::from`. The example `window` has all of it.
- The format has to be a `Unorm` one, such as `Bgra8Unorm`, and not `Bgra8UnormSrgb`. Windows often suggest the latter.

## Colors and paints

A `Paint` says with which colors, whether filled or as a line, and how to combine the result with what is below.

```rust
use pwart::{BlendMode, Cap, Color, Paint, Point, Shader, Stroke};

let blue = Color::from_rgba8(0x25, 0x63, 0xeb, 0xff);
let plain = Paint::solid(blue);
let translucent = Paint::solid(blue.with_alpha(0.5));
let line = Paint::solid(blue).with_stroke(Stroke::new(2.0).with_cap(Cap::Round));
let shiny = Paint::new(Shader::linear_gradient(
    Point::new(0.0, 0.0),
    Point::new(0.0, 100.0),
    &[(0.0, blue), (1.0, Color::WHITE)],
));
let darker = Paint::solid(blue).with_blend(BlendMode::Multiply);
```

Gradients have the coordinates of what is being drawn. To give every button the same gradient, move the canvas instead of the button.

## Transforms and clips

`with_save` undoes every transform and clip at the end.

```rust
use pwart::{Canvas, Color, Paint, Point, RRect, Rect};

let mut canvas = Canvas::new();
canvas.scale(2.0, 2.0); // for a screen with two pixels per unit
canvas.with_save(|canvas| {
    canvas.translate(100.0, 40.0);
    canvas.rotate(0.3);
    canvas.clip_rrect(&RRect::uniform(Rect::from_xywh(-30.0, -20.0, 60.0, 40.0), 6.0));
    canvas.draw_circle(Point::new(0.0, 0.0), 35.0, &Paint::solid(Color::BLACK));
});
// Here, only the scale is left.
# canvas.finish();
```

Each transform applies inside of those before it: after `translate`, the circle is drawn and turned around the new origin. Clips only ever get smaller.

## Text

pwart draws **glyphs**, not strings. A font turns a piece of text into glyphs:

```rust
use pwart::{Canvas, Color, Paint, Point, text::{FontFace, ShapeOptions}};

# let data = ttf_noto_sans::REGULAR;
let face = FontFace::from_bytes(data, 0)?; // `data` is the content of a font file
let line = face.shape("Tiếng Việt", 24.0, &ShapeOptions::default())?;

let mut canvas = Canvas::new();
let baseline = 20.0 + face.metrics(24.0).ascent;
canvas.draw_glyphs(&line.run, Point::new(20.0, baseline), &Paint::solid(Color::BLACK));
assert!(line.advance > 100.0 && !line.has_missing_glyphs());
# Ok::<(), Box<dyn std::error::Error>>(())
```

- Text looks thinner than in other programs on macOS. `text::macos_smoothing` shows how to draw it like them.
- Keep the `FontFace` for as long as its text may be drawn again.
- Where to break lines, which font to use for which characters, and right-to-left paragraphs are up to you. The example `text` breaks lines at spaces.
- pwart never looks for fonts on the computer. The crate `fontique` can, see `crates/pwart_host/src/fonts.rs`.

## Images

```rust
use pwart::{AlphaType, Canvas, Color, Image, Paint, Rect, Sampling};

let pixels = vec![200_u8; 4 * 64 * 64]; // red, green, blue, alpha, row by row
let image = Image::from_rgba8(64, 64, pixels, AlphaType::Unpremultiplied)?;
let place = Rect::from_xywh(10.0, 10.0, 120.0, 120.0);

let mut canvas = Canvas::new();
let paint = Paint::solid(Color::BLACK); // only its alpha and blend mode matter
canvas.draw_image(&image, image.bounds(), place, Sampling::Linear, &paint);
# canvas.finish();
# Ok::<(), pwart::ImageError>(())
```

pwart does not read files such as JPEG. Keep the `Image` as well: its texture lives as long as it does.

## Groups and effects

A layer is drawn on its own and then put down as a whole. Use one if something should happen to several shapes together.

```rust
use pwart::{Canvas, Color, Filter, LayerPaint, Paint, Point, RRect, Rect};

let mut canvas = Canvas::new();
let faded = LayerPaint::new().with_alpha(0.5).with_filter(Filter::Blur(2.0));
canvas.with_layer(None, &faded, |canvas| {
    canvas.draw_circle(Point::new(40.0, 40.0), 20.0, &Paint::solid(Color::BLACK));
    canvas.draw_circle(Point::new(60.0, 40.0), 20.0, &Paint::solid(Color::WHITE));
});

// Frosted glass: blur what is already there.
let panel = RRect::uniform(Rect::from_xywh(0.0, 0.0, 100.0, 40.0), 8.0);
canvas.filter_backdrop(&panel, &[Filter::Blur(10.0)]);
# canvas.finish();
```

Layers cost time and memory. A single translucent shape needs none: give its color an alpha. For the shadow of a box, use `draw_box_shadow`, which needs none either.

## Fast programs

1. **Keep what does not change:** fonts, paths, images and pictures. Caches find them by identity. A path that is built again in every frame is new every time.
2. **Do not draw if nothing changed.** Ask for a frame when something did.
3. **For everything that scrolls or hardly changes, use `render_tiled`** with a `TileCache`. Record the whole content, not just what is visible. After a change, record it again: the cache finds out what is different.
4. **Shrink large photos in advance** with `pwart::raster::prepare_images`, on another thread.
5. **Build with `--release`.** Without it, the CPU part is many times slower.

`Renderer::stats` tells what a frame consisted of. [Performance](performance.md) has numbers.

## When something goes wrong

- **Strange numbers** such as NaN never cause a panic. What cannot be drawn is left out, see the [edge cases](api.md#edge-cases).
- **`render` returns an error:** nothing was drawn. After `Error::OutOfMemory`, the next frame may work again.
- **The GPU is lost,** which can happen at any time: `backend.is_lost()` is true. Make a new backend and renderer, and draw the same pictures again.
- **Something looks wrong:** draw it with `pwart::raster::render`. If that looks the same, the commands are the problem. If not, it is a bug in pwart.
