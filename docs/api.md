# API

What every operation means, including edge cases. To learn pwart, begin with the [guide](guide.md). For all functions with their types, run `cargo doc -p pwart --open`.

## Stability

The public API is what the crate `pwart` offers. The crates behind it are internal, and can change at any time.

| Part | Promise |
|---|---|
| `pwart::*`, `pwart::text`, `pwart::raster` | Names and meaning are settled. Changes need a good reason |
| `pwart::gpu`, `pwart::backend` | The same, except for what is in `gpu::hal` |
| `pwart::gpu::hal` | Grows with every backend. Only matters for those who write one |
| `pwart::display_list` | Follows what the renderers need. Can change in any version |

Alpha versions such as `0.1.0-alpha.1` promise nothing: each one can break programs. From 0.1.0 on:

- A change that breaks programs raises the version from 0.1 to 0.2, and so on. Before a name disappears, it is `#[deprecated]` for one version, with a hint about what to use instead.
- New variants of enums that may grow, such as `Shader`, `Filter` and all errors, do not count as breaking. They are `#[non_exhaustive]`, so a `match` needs a case for everything else.
- Structs such as `RenderLimits` can get new fields. Use `..Default::default()`.
- How things look may change within the tolerances of [testing](testing.md). Anything beyond that is a bug, or a breaking change.

A new public item needs a comment if its name does not say everything: units, limits, and what happens to strange input. How to choose names is in [D33](decisions.md#d33-names-and-what-is-public).

## Example

```rust
use pwart::{Affine, Canvas, Color, Paint, Point, RRect, Rect};

let mut canvas = Canvas::new();
canvas.concat(Affine::scale(2.0, 2.0)); // the host applies the DPI scale

canvas.draw_rrect(
    &RRect::uniform(Rect::from_xywh(20.0, 20.0, 200.0, 80.0), 12.0),
    &Paint::solid(Color::from_rgba8(0x33, 0x66, 0xff, 0xff)),
);

canvas.with_save(|c| {
    c.clip_rect(Rect::from_xywh(20.0, 120.0, 200.0, 40.0));
    c.draw_glyphs(&run, Point::new(24.0, 146.0), &Paint::solid(Color::BLACK));
});

let picture = canvas.finish();
renderer.render(&picture, &target, Some(Color::WHITE))?;
```

## Geometry

```rust
pub struct Point { pub x: f32, pub y: f32 }
pub struct Rect { pub left: f32, pub top: f32, pub right: f32, pub bottom: f32 }
pub struct Radius { pub x: f32, pub y: f32 }
/// Radii order: top-left, top-right, bottom-right, bottom-left (as in CSS).
pub struct RRect { pub rect: Rect, pub radii: [Radius; 4] }
/// x' = a*x + c*y + e,  y' = b*x + d*y + f  (as in CSS `matrix()`).
pub struct Affine { pub a: f32, pub b: f32, pub c: f32, pub d: f32, pub e: f32, pub f: f32 }
```

- Radii are normalized using the CSS rule: if two radii add up to more than a side, **all** of them are scaled down by the same factor.
- `A.then(B)` means apply `A` first, then `B`. There is no `*` operator, to avoid confusion about the order.

## Color

```rust
/// Non-premultiplied, sRGB-encoded. Usually, components are in 0..=1.
pub struct Color { pub r: f32, pub g: f32, pub b: f32, pub a: f32 }

Color::from_space(ColorSpace::DisplayP3, 1.0, 0.0, 0.0) // redder than sRGB can be
Color::WHITE.brightened(3.0)                            // HDR: three times as much light
image.with_color_space(ColorSpace::DisplayP3)           // the same pixels, but mean P3
```

The API takes non-premultiplied colors. The renderer converts them; users do not need to care. NaN counts as 0.

Colors that sRGB does not have lie outside of 0 to 1. They need a target with the format `Rgba16Float`, which the host has to show as **extended sRGB**: encoded like usual, not linear. All other targets show the closest components instead.

- On such a target, `Plus` can get brighter than white. The blend modes from `Multiply` on, and programs, still limit colors to 0 to 1, because their formulas mean nothing beyond that.
- Color matrices only keep the range on wide targets. Everywhere else, their results are limited to 0 to 1.
- Images have 8 bits per channel, whatever their space. There are no HDR images yet.

## Paint

```rust
pub struct Paint {
    pub style: PaintStyle,
    pub shader: Shader,
    pub alpha: f32,          // multiplied into the shader output
    pub blend: BlendMode,    // default: SrcOver
}

pub enum PaintStyle { Fill, Stroke(Stroke) }

pub struct Stroke {
    pub width: f32,
    pub join: Join,          // Miter, Round, Bevel
    pub cap: Cap,            // Butt, Round, Square
    pub miter_limit: f32,    // default: 4
    pub dash: Option<Dash>,
    pub fills: bool,         // default: false
}

pub struct Dash { pub lengths: Arc<[f32]>, pub offset: f32 }

pub enum Shader {
    Solid(Color),
    LinearGradient { start: Point, end: Point, stops: Arc<[ColorStop]>, tile: TileMode },
    RadialGradient { center: Point, radius: Radius, stops: Arc<[ColorStop]>, tile: TileMode },
    ConicGradient { center: Point, start_angle: f32, stops: Arc<[ColorStop]> },
    TwoCircleGradient { start_center: Point, start_radius: f32, end_center: Point, end_radius: f32, stops: Arc<[ColorStop]>, tile: TileMode },
    Image { image: Image, source: Rect, transform: Affine, tile_x: TileMode, tile_y: TileMode, sampling: Sampling },
    Program { program: Program, params: Arc<[f32]>, image: Option<Image> },
}

pub struct ColorStop { pub offset: f32, pub color: Color }
pub enum TileMode { Clamp, Repeat, Mirror, Decal }   // Decal: transparent outside
pub enum Sampling { Nearest, Linear }                // default: Linear
```

- `Shader::linear_gradient`, `radial_gradient`, `conic_gradient`, `image` and `program` are short forms of the variants. `with_tile_mode` changes the default, `Clamp`.
- Gradients interpolate **premultiplied** colors, as in CSS. Otherwise, fading from an opaque color to `transparent` picks up a gray tint.
- Shader coordinates are in local space at the time of drawing.
- Angles are in radians. Angle 0 of `ConicGradient` points right and increases clockwise. CSS starts at the top, so the browser subtracts π/2. It always covers exactly one turn, so there is no tile mode; for `repeating-conic-gradient` the browser repeats the stops.
- `TwoCircleGradient` is `createRadialGradient` of the HTML canvas, and `fx`, `fy` and `fr` of SVG. Points that no circle touches stay transparent.
- Stop offsets are clamped to 0 to 1, and none may be smaller than the one before it, as in CSS. Stops sharing an offset make a hard edge.
- `Shader::Image` tiles only the `source` part of the image, rounded out to whole pixels. `transform` maps image pixels to local space.
- With `Sampling::Linear`, images that are shrunk to half their size or less are averaged first, so that no pixel gets lost. This only looks at `source`: nothing around it bleeds in, and tiles still fit together. `Nearest` does not do that.

## Programs

```rust
let ripples = Program::new("
    param center: vec2;
    param time;
    let wave = 0.5 + 0.5 * sin(distance(p, center) * 0.3 - time);
    return vec4(mix(vec3(0.1, 0.2, 0.6), vec3(0.9), wave), 1.0);
")?;
let shader = Shader::program(&ripples, &[40.0, 50.0, seconds]);
```

A program computes the color of each point `p`, in local units. The language is a small part of WGSL; the documentation of `Program` lists all of it.

- `params` holds the numbers of all parameters, one after the other. Changing them costs nothing.
- Results are colors that are not premultiplied, limited to 0 to 1.
- There are no loops, at most 256 instructions, and at most 16 values at the same time, one of them `p` at the beginning. `Program::new` explains what is wrong, with the line.
- Make a program once and keep it. Reading the source is fast, but not free.
- Programs are carried out one instruction at a time, see [D30](decisions.md#d30-interpret-programs-instead-of-compiling-them). They cost more than built-in paints, so use those where they can do the same.

## Strokes

```rust
let stroke = Stroke::new(3.0).with_join(Join::Round).with_cap(Cap::Round);
canvas.draw_path(&path, &Paint::solid(blue).with_stroke(stroke));
```

- The style of a paint applies to rects, rrects, paths and glyphs. Images ignore it.
- The line is centered on the path. CSS borders lie inside of the box instead: use `draw_drrect` for them.
- Width and dashes are in local units, for text as well. A non-uniform scale or skew distorts the pen together with the path.
- `Miter` joins that would be longer than `miter_limit` times the width become `Bevel`.
- Where a curve reverses at a cusp, the turn is always round, whatever the join.
- Dashes begin anew with every contour and continue around corners. On closed contours, the last dash runs on into the first one. Dashes of length zero are dots with round or square caps, and invisible with butt caps.
- A contour that never gets anywhere, such as a line to its own start, is a dot in the same way.
- `with_fill` covers the inside as well, as one shape: nothing shows twice if the color is translucent. The inside follows the fill rule of the path. This is `kStrokeAndFill` in Skia.

**Bolder text.** A stroke with `with_fill` around glyphs makes them thicker by half of its width on every side. Their advances stay the same. Color glyphs do not change.

Browsers on macOS do this with all text, which looks thin next to them otherwise. `text::macos_smoothing` returns the width that they use, in device pixels. It is up to the program whether to follow them, because pwart draws the same on every system. Each new glyph takes about five times as long as without a stroke, and is then cached as usual.

## Blend modes

`BlendMode` has the 13 Porter-Duff operators, from `Clear` to `Plus`, and the 15 blend modes of CSS, from `Multiply` to `Luminosity`. The formulas follow [Compositing and Blending Level 1](https://drafts.csswg.org/compositing-1/).

- Shapes only affect pixels they cover. A half-covered pixel ends up halfway between before and after. The exception is `Plus`, which adds half of the source.
- Layers affect everything inside their bounds and the clips. For `Clear`, `Src`, `SrcIn`, `DstIn`, `SrcOut` and `DstAtop`, this includes pixels where the layer is empty. This makes `DstIn` a mask: whatever the layer does not cover is erased.
- CSS isolates groups: put a `save_layer` around the stacking context that `mix-blend-mode` must not reach beyond.
- Only `SrcOver`, `DstOver`, `DstOut`, `SrcAtop`, `Xor` and `Plus` are free. All others read what is below, which costs a copy and a new render pass.

## Path

```rust
let mut b = PathBuilder::new();
b.move_to(p0).line_to(p1).quad_to(c, p2).cubic_to(c1, c2, p3).close();
b.add_rect(rect).add_rrect(&rrect); // whole contours, clockwise on screen
let path: Path = b.finish(FillRule::NonZero); // or EvenOdd
```

`Path` is immutable, cheap to clone, and has a stable id for use as a cache key. Open contours are implicitly closed when filling, but not when stroking. A segment without a current point starts at its own first point, and after `close` the next contour starts where the closed one did, both as in the HTML canvas.

Path positions are rounded to 1/1024 of a pixel in device space, so that scrolling can reuse cached masks. Keep a `Path` and draw it again instead of rebuilding it every frame: the cache recognizes paths by id, not by content.

### Combining paths

```rust
let bitten = card.combine(&circle, PathOp::Difference)?; // also Union, Intersect, Xor
let outline = letters.simplified()?;                   // the same area without overlaps
```

- Both return an error if a path is not finite, or if there are more places where lines cross than anyone can wait for.
- Curves stay curves, and points that do not change come out exactly as they went in.
- The result has no overlaps and winds the same way everywhere. Neighbors merge without a seam.
- Use it for shapes that are drawn often or need an outline. To only draw an intersection once, a clip is cheaper.

## Canvas

```rust
impl Canvas {
    pub fn new() -> Self;
    pub fn finish(self) -> Picture;

    // State
    pub fn save(&mut self);
    pub fn restore(&mut self);
    pub fn with_save(&mut self, f: impl FnOnce(&mut Self));
    pub fn save_layer(&mut self, bounds: Option<Rect>, layer: &LayerPaint);
    pub fn save_layer_3d(&mut self, bounds: Rect, matrix: &Matrix4, layer: &LayerPaint);
    pub fn concat(&mut self, transform: Affine); // also translate, scale, rotate

    // Clip, always intersecting
    pub fn clip_rect(&mut self, rect: Rect);
    pub fn clip_rrect(&mut self, rrect: &RRect);
    pub fn clip_path(&mut self, path: &Path);

    // Drawing
    pub fn draw_rect(&mut self, rect: Rect, paint: &Paint);
    pub fn draw_rrect(&mut self, rrect: &RRect, paint: &Paint); // also draw_circle
    pub fn draw_drrect(&mut self, outer: &RRect, inner: &RRect, paint: &Paint);
    pub fn draw_path(&mut self, path: &Path, paint: &Paint);
    pub fn draw_image(&mut self, image: &Image, src: Rect, dst: Rect, sampling: Sampling, paint: &Paint);
    pub fn draw_glyphs(&mut self, run: &GlyphRun, origin: Point, paint: &Paint);
    pub fn draw_box_shadow(&mut self, shape: &RRect, shadow: &BoxShadow);
    pub fn filter_backdrop(&mut self, shape: &RRect, filters: &[Filter]);
    pub fn draw_picture(&mut self, picture: &Picture, transform: Affine);
}

pub struct LayerPaint { pub alpha: f32, pub blend: BlendMode, pub filters: Vec<Filter> }
pub struct BoxShadow { pub offset: Point, pub blur_sigma: f32, pub spread: f32, pub color: Color, pub inset: bool }
```

- `concat` applies the new transform **inside** the current one, like Skia and the HTML canvas.
- `restore` restores both the transform and the clip; for `save_layer` it also composites the layer.
- `save_layer` draws what follows on its own, starting out transparent. Clips that are already active apply once, to the finished layer. Clips made inside end with it. `bounds` is in local coordinates and rounded out to whole device pixels; content outside is cut off, which keeps layers small. `with_save` and `with_layer` close themselves.
- `save_layer_3d` does the same, but then turns the finished layer in space. `Matrix4` follows CSS: `rotate_y(0.5).then(perspective(800.0))`. The layer is flat and gets as many pixels as it needs where it is closest to the viewer, so `bounds` is required.
    - Layers do not cut through each other. Draw those that are farther away first. For `preserve-3d`, multiply the matrices.
    - For `backface-visibility: hidden`, leave out layers for which `Matrix4::shows_front` is false.
    - Modes such as `DstIn` only change pixels that the layer covers.
    - Where a layer is much farther away on one side, fine details there can flicker, because linear filtering only looks at four pixels.
- Axis-aligned clip rects are intersected as geometry, so clipping twice along the same edge fades it only once. The coverage of all other clips is multiplied.
- `draw_drrect` draws the coverage of `outer` minus that of `inner`, used for a `border` with the same color on all four sides. Nothing is left where the edges coincide, so a side may have zero width. An empty `inner` leaves no hole.
- `draw_picture` copies the commands of another picture, but not the paths, glyphs and images they use. Transforms and clips in it end with it. It belongs to the current layer, so blend modes and backdrop filters in it see what is already there.
- `draw_image` stretches `src`, in image pixels, over `dst`. Pixels outside `src` never bleed in. The shader of `paint` is ignored; its alpha and blend mode are used.

## Shadows and filters

```rust
canvas.draw_box_shadow(&shape, &BoxShadow::new(offset, blur_sigma, color).with_spread(2.0));

let layer = LayerPaint::new()
    .with_filter(Filter::Blur(4.0))
    .with_filter(Filter::saturate(1.5));
canvas.with_layer(None, &layer, |c| { /* ... */ });

canvas.filter_backdrop(&panel, &[Filter::Blur(10.0)]); // frosted glass
canvas.draw_rrect(&panel, &translucent_white);

pub enum Filter {
    Blur(f32),
    DropShadow(DropShadow),   // offset, blur_sigma, color
    ColorMatrix([f32; 20]),   // brightness(), contrast(), grayscale(), sepia(), ...
}
```

- `blur_sigma` is the standard deviation, in local units. The blur radius of CSS `box-shadow` and `text-shadow` is twice the sigma, so the browser halves it. The argument of `blur()` and `drop-shadow()` in CSS filters is already the sigma.
- `draw_box_shadow` does not draw the part under `shape` (or outside `shape` when `inset`), as in CSS. Draw outer shadows before the box, `inset` ones on top of its background, and the last one of a CSS list first.
- `spread` makes the shadow larger, or the hole of an `inset` shadow smaller. Square corners stay square and small radii grow less than large ones, as in CSS. Without blur, the edges are as sharp as those of any shape.
- Box shadows are far cheaper than `DropShadow`: they need no layer. Use `DropShadow` for text, paths and groups. For CSS `text-shadow`, draw the text twice: blurred in a layer, then sharp on top.
- Filters of a layer apply in order, and before its alpha, blend mode and the clips around it. `bounds` cuts the content before the filters, so a blur reaches beyond them. Outside of the content is transparency.
- Blurs and offsets follow the transform at `save_layer`. Under rotation combined with a non-uniform scale, the blur has the right width and height, but not the slant.
- `filter_backdrop` replaces what has been drawn inside of `shape` in the current layer. For CSS `backdrop-filter`, that layer should be the backdrop root. The clips limit where the result shows, not what is read. Edges act like mirrors, so nothing from outside leaks in. A rotated shape uses the edges of its bounding box instead, so there it can.
- Color matrices work on sRGB colors that are not premultiplied. A matrix that adds alpha also fills the empty part of a layer, so give that layer bounds.

## Text

```rust
use pwart::text::{FontFace, ShapeOptions};

let face = FontFace::from_bytes(data, 0)?;          // 0: the only font in the file
let shaped = face.shape("Tiếng Việt", 16.0, &ShapeOptions::default())?;
canvas.draw_glyphs(&shaped.run, Point::new(x, baseline), &paint);
x += shaped.advance;

pub struct GlyphRun {
    pub font: Font,
    pub size: f32,
    pub glyphs: Arc<[PositionedGlyph]>, // id + offset from the origin on the baseline
}
```

- `shape` handles only text with a single font, script and direction. Itemization, bidi, font fallback and line breaking are up to the caller. `ShapedText` also holds the advance and the source position of every glyph, for line breaking and cursors. `has_char` and `has_missing_glyphs` help to choose fallback fonts.
- `ShapeOptions` can set the direction, the language and OpenType features. The script is guessed from the text.
- `FontFace::metrics` gives ascent, descent, line gap and underline for a size. Draw underlines with `draw_rect`.
- `GlyphRun::intercepts(top, bottom)` gives the ranges of x where glyphs cross a horizontal band, for underlines that leave a gap there (`text-decoration-skip-ink`). They are relative to the origin of the run and do not overlap. Each glyph counts as a whole, from its leftmost to its rightmost place in the band. How much more space to leave is up to the caller. Glyphs without an outline are left out, and a band that is empty or NaN gives nothing.
- **Variable fonts:** `face.axes()` lists what can be changed, and `face.with_variations(&[(*b"wght", 650.0)])` returns a face with other values. Keep it, like any other face.
- **Slanted fonts:** `face.with_slant(FontFace::ITALIC_ANGLE)` is for families without an italic font. It slants outlines, images and drawings around the baseline by 14 degrees, as browsers do. The glyphs are slanted, not the canvas: baselines stay sharp, and gradients stay as they are. For a bold font, see [strokes](#strokes).
- **Emoji of Apple** are drawn 1/8 of the font size lower than their font says, as macOS and its browsers do.
- **Color fonts:** glyphs from `COLR` tables, versions 0 and 1, are drawings that stay sharp at any size. They become part of the picture while text is being recorded. `face.with_palette(1)` chooses other colors, if the font has them. The color of the text is used where the font asks for it.
- `Font` is a handle to a `GlyphSource`, a trait with three functions: the outline of a glyph, and optionally a picture or an image of it. `FontFace` implements it for font files; hosts can implement it for their own glyphs, such as icons.
- Glyph positions are rounded: along the line to a quarter of a device pixel, across to a whole one. Rotated and skewed text uses quarters both ways. Glyphs larger than 128 device pixels are not rounded.
- Glyphs with an image or a picture, such as emoji, keep their colors. Only the alpha of the paint, the alpha of a solid color, and the blend mode apply to them.
- `ShapedText::position_of` and `index_at` convert between places in the text and on the line, for cursors, selections and clicks. Positions count from the left end of the run in both directions. In text from right to left, the start of the text is therefore at `advance`, and the start of a selection is its right edge. `ShapedText::direction` tells which one it is.
- Fonts are untrusted data. `from_bytes` rejects unusable ones; glyphs that turn out to be broken are not drawn.

Keep a `FontFace` for as long as its text may be drawn again. Glyphs are cached per face, so loading the same file twice does the work twice.

## Image

```rust
let image = Image::from_rgba8(width, height, pixels, AlphaType::Unpremultiplied)?;
```

`Image` is immutable; upload happens on first render. Returns an error if the length of `pixels` does not match the size, or if the image is empty. The renderer keeps the texture for as long as the image exists.

Large photos that are drawn small have to be shrunk first. This takes a few milliseconds for each, in the frame that shows them first. To avoid that, call `pwart::raster::prepare_images(&picture)` on another thread before drawing the picture. The copies are kept in the `Image`, so every renderer finds them.

## Rendering

```rust
// The host owns the device, so it can share it with its own rendering.
let backend = WgpuBackend::new(device, queue);
let backend = MetalBackend::new(device).unwrap(); // or this, on macOS and iOS

let mut renderer = Renderer::new(backend, RendererOptions::new(target_format))?;
renderer.render(&picture, &target, clear)?;

// pwart_raster: no GPU required.
let pixmap: Pixmap = pwart::raster::render(&picture, width, height, clear);
```

`clear` is an `Option<Color>`; `None` keeps the target's previous contents (for the CPU renderer: transparent pixels). `Renderer::render` submits the work without waiting for the GPU, and returns an error without drawing when the picture does not fit in the device's buffer limits. `Renderer::stats` tells how many draw calls the last frame took. If `target_format` is an sRGB format, `Renderer::new` returns an error, see [D4](decisions.md#d4-blend-in-srgb-space). Make the target copyable if you can (`COPY_SRC` in `wgpu`, not `framebufferOnly` in Metal): blend modes that read the target then work directly on it. Without it, the whole picture takes a detour through a layer, and if `clear` is `None` as well, `render` returns `Error::TargetNotReadable`.

### Scrolling and small changes

```rust
let mut cache = TileCache::new(); // one for each scroll area
renderer.render_tiled(&mut cache, &TiledPicture {
    picture: &page,                      // not moved: always in its own coordinates
    area: Rect::from_ltrb(0.0, 80.0, 800.0, 600.0), // where it shows on the target
    origin: Point::new(0.0, 80.0 - scroll_y),       // where its corner is
    background: Color::WHITE,
}, &target, None)?;
```

Finished parts are kept on tiles, so scrolling draws only what comes into view. After a change, record the picture again and pass it in: the cache finds out by itself which pixels are different. Keep glyph runs, images and paths instead of making new ones, because clones are recognized at once and copies have to be compared.

- The result is the same as that of `render`, pixel by pixel, with two exceptions. Blend modes and backdrop filters see the picture and its `background`, but not what is on the target. And a backdrop filter that is partly out of view still reads what is there, while `render` treats the edge of the target as a mirror.
- `origin` and `area` are rounded to whole pixels. Scrolling by fractions would need every tile again.
- With a translucent `background`, or where the picture erases it, the target shows through.
- Zooming, or any other change of the transforms, draws everything again.

### Limits

Anyone can put a path on a web page that takes seconds, or a thousand blurred layers. `Renderer::set_limits` says how much is allowed per frame; the default leaves room for everything that is not absurd.

- `path_steps`: work for turning new paths into masks. What does not fit is left out and counted in `FrameStats::postponed`: draw another frame and it appears. A path that exceeds the limit on its own never does, and is counted in `refused`. The CPU renderer has no such limit.
- `layer_bytes`: memory for layers and filters. When it runs out, layers are drawn in several parts, which takes longer but changes nothing. Layers that do not even fit alone are left out and counted in `refused`.
- `pixels`: how much the GPU draws for each picture, counted again for everything on top of each other. Clips, filters, programs and special blend modes count several times. What exceeds it is left out and counted in `refused`. The default covers a 4K screen 240 times.

### Memory

When the GPU has no memory left, `render` returns `Error::OutOfMemory`, draws nothing, and gives back everything that can be made again. Try again in the next frame. `Renderer::free_memory` does the same on request, such as when a phone asks for it. On the web, a lack of memory only shows as a lost device.

### Who rasterizes paths

`Renderer::set_path_method` chooses between the CPU and compute shaders. The default, `Auto`, uses compute shaders for masks from 128 x 128 pixels on, if the backend has them. Both look the same, except for a rounding error of at most 2 of 255.

### Losing the device

`Backend::is_lost` tells whether the GPU stopped working, for example after a driver update. Make a new backend and a new `Renderer`, and go on with the same pictures and tile caches. This is most common on the web, where browsers take the GPU away for several reasons. With `wgpu`, this needs a `WgpuContext`: hosts with a device of their own have to register the callback of `wgpu` themselves, because there can be only one.

### Measuring

`Renderer::start_profiling` takes a clock and makes `times` and `take_gpu_time` work. `stats` always counts. See [performance](performance.md).

### On the web

Everything works as elsewhere, with one exception: nothing can wait for the GPU. `Offscreen::read` returns an error there. Use `WgpuBackend::read_texture_async` instead. `crates/pwart_web` is a complete example, including what to do when the GPU is lost.

### Backends

`Renderer<B>`, `TileCache<B>` and `Offscreen<B>` work with any `B` that implements `pwart::gpu::hal::Backend`. Pictures do not depend on it.

| Backend | Feature | Platforms | Textures of the host |
|---|---|---|---|
| `pwart::backend::metal::MetalBackend` | `metal` | macOS, iOS | `MetalTexture::from(texture)` |
| `pwart::backend::wgpu::WgpuBackend` | `wgpu` | all | `WgpuTexture::from(texture)` |

Both features are on by default. Without `wgpu`, pwart does not depend on it at all. `WgpuContext` and `MetalBackend::system_default` make a device for hosts that have none. A `MetalBackend` and everything made with it stay on the thread that created them.

## Edge cases

| Input | Behavior |
|---|---|
| NaN or infinity in geometry | Skip the command. Clip: the clip becomes empty |
| NaN or infinity in a transform | Draw nothing until the matching `restore` |
| Singular transform (determinant 0) | Draw nothing. Clip: the clip becomes empty |
| Rect with `left >= right` or `top >= bottom` | Fill: draw nothing. Clip: the clip becomes empty |
| Radius that is not positive in x or y | Square corner |
| `alpha` outside 0 to 1 | Clamped to that range, NaN counts as 0 |
| `Stroke.width` that is not positive or not finite | Draw nothing. No implicit hairline as in Skia. With `with_fill`, a finite one leaves only the inside |
| `miter_limit` below 1 or NaN | Treated as 1 |
| Dash lengths that are negative, not finite, or all zero | Solid line |
| Odd number of dash lengths | The pattern is repeated once |
| More than 100,000 dashes and gaps in a contour | Solid line |
| Gradient with no stops / one stop | Draw nothing / solid color |
| Gradient with zero length or radius | Solid color of the last stop |
| `TwoCircleGradient` with the same circle twice, or without any positive radius | Draw nothing |
| Program with the wrong number of `params`, or with NaN or infinity in them | Draw nothing |
| NaN as the result of a program | Any color. No crash |
| `save_layer_3d` seen from the side, or behind the viewer | The layer and its content are not drawn |
| `save_layer_3d` that reaches behind the viewer | Cut off in front of the viewer |
| Values for axes that a font does not have, NaN or infinity | Ignored. Others are limited to the range of the axis |
| Image larger than the device allows | `render` returns an error, unless a smaller copy is enough |
| `TiledPicture` with NaN in `area` or `origin` | Shows nothing, or treats it as 0 |
| Path without segments, or with NaN or infinity | Draw nothing. Clip: the clip becomes empty |
| `GlyphRun.size` that is not positive or not finite, or too small for its stroke | Draw nothing |
| Glyph with NaN or infinity in its offset, or unknown to the font | Skip that glyph |
| Extra `restore` | Ignored, with a `debug_assert!` |
| `save` without `restore` | Closed automatically by `finish` |
| `blur_sigma` that is negative | No blur. Same for NaN and infinity in filters |
| Blur larger than 256 device pixels | Treated as 256 |
| `BoxShadow` with NaN or infinity in a length | Draw nothing |
| `BoxShadow` whose `spread` leaves nothing of the shadow | Draw nothing. `inset`: the whole box is in shadow |
| `DropShadow` moved by more than 4096 device pixels, or not finite | The filter is left out |
| Color matrix with NaN or infinity | The filter is left out |
| Layer larger than a texture can be, because of its filters | Cut off, as far from the visible part as possible |
| `save_layer` with bounds that are empty, NaN or infinite | The layer and its content are not drawn |

## Differences from Skia

| Skia | pwart | Reason |
|---|---|---|
| Draw directly on a canvas or record through `SkPictureRecorder` | Always record | A single code path |
| Hairline when the width is 0 | Draws nothing | Matches `border-width: 0` |
| `drawString`, `SkTextBlob` | Positioned glyphs only | The browser does its own layout |
| Clips support difference | Intersection only | CSS does not need it |
| `SkMatrix` has perspective | Only layers have it | See [D8](decisions.md#d8-canvas-accepts-affine-transforms-only) |
| Runtime effects are compiled | Programs are interpreted | See [D30](decisions.md#d30-interpret-programs-instead-of-compiling-them) |
