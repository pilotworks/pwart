# Roadmap

Milestones are ordered by dependency and carry no dates. A milestone is done when all its completion criteria are met and [parity](parity.md) is updated.

**Write by hand** items are the core algorithms, written in this repo instead of taken from a library. Reading for each milestone is in [learning](learning.md).

**Current:** M1 to M9 and most of M10 are written and pass on macOS, on `wgpu` and on Metal. CI runs all tests on macOS, and on Linux and Windows with GPUs in software. It also runs in a browser, on one computer so far. Open: real GPUs on Linux and Windows, and anything on iOS or Android.

## Platform support

pwart targets every platform `wgpu` reaches with a WebGPU-class GPU. Platforms are verified in steps, so that portability problems surface early without slowing down the core work:

| When | Platforms | What is verified |
|---|---|---|
| M0 | macOS | Tests and viewer |
| M1 | Linux, Windows, Web | CI builds all three; tests run on Linux and Windows, on a software adapter if needed |
| After M4 | Linux, Windows, Web | The viewer runs on real hardware, in a real browser for Web |
| M8 | iOS, Android | The viewer runs on a device, with measurements |

Rules that keep every platform possible from the start:

- Stay within the default WebGPU limits. Anything beyond them is optional and has a fallback.
- Never block on the GPU while rendering. The web cannot wait; only readback for tests and export may block.
- The library never reads files, looks up system fonts or creates windows on its own. The host passes the data in.

## M0. Scaffold and first pixels

- Cargo workspace with the crates from [architecture](architecture.md); CI runs build, test, clippy and fmt.
- The viewer opens a window, clears the background, and handles resize and DPI.
- Render to a texture, read it back to the CPU and save a PNG. Every later image test needs this. Note that `bytes_per_row` must be a multiple of 256.

**Write by hand:** a triangle, then a rect given in pixel coordinates. M1 replaced both with the instanced `shape` pipeline.

**Done when:** a test without a window draws a rect and finds the right color in every pixel.

## M1. Canvas, Picture and batching

- Geometry, color, `Canvas`, `Picture`, `save`/`restore`/`concat`.
- CPU renderer for rects; a tool for comparing CPU and GPU images.
- Instanced draws with transform and paint tables.
- CI for Linux, Windows and `wasm32`.

**Write by hand:** `Affine`, bounds after a transform, the batching algorithm.

**Done when:**
- 10,000 rects with the same blend mode fit in one draw call.
- Randomized test: rendering with and without batching gives identical images.
- CI is green on every platform listed for M1 under [Platform support](#platform-support).

## M2. CSS boxes

- Rrects with separate radii per corner, `draw_drrect`, borders.
- Linear, radial and conic gradients. Images and tile modes.
- Rect and rrect clips, nested to any depth.

**Write by hand:** the rrect SDF and its AA, radius normalization, gradients.

**Done when:** rrects stay sharp under non-uniform scale, rotation and skew; gradients to `transparent` have no gray tint.

## M3. Path fill on the CPU

- `Path`, `PathBuilder`, quad and cubic flattening.
- `NonZero` and `EvenOdd` fill with area coverage.
- Mask atlas, path clips.

**Write by hand:** flattening, coverage accumulation, the atlas packer.

**Done when:** a self-intersecting star is correct under both rules; atlas slots do not bleed into each other; fuzzing finds no panics.

A `font-rs`-style accumulation buffer sums signed areas, so it does not handle `NonZero` correctly when contours overlap. General fills need to track winding per scanline. How this is done is described in [architecture](architecture.md#paths).

## M4. Text

- Font reading, shaping, outlines, a glyph cache with subpixel positions.
- Color emoji, at least as bitmaps.
- A library for finding system fonts, see [D14](decisions.md#d14-hosts-find-system-fonts-with-fontique). It stays outside the core: the web has no system font access, so hosts must be able to pass font bytes in.

**Write by hand:** the glyph cache, the atlas page eviction policy.

**Done when:** `Tiếng Việt: ẫ ợ ỹ` renders correctly in both precomposed (NFC) and decomposed (NFD) form; scrolling a page of text does not rasterize existing glyphs again.

> **First real use.** After M4 there are boxes, images and text, enough for a real application. Do two things here: run the viewer on Linux, Windows and the web, and connect the browser's layout to render a static HTML page. Real needs then decide the order of the following milestones. Also try a small non-browser scene, such as a chart, to check that the API is not shaped by the browser alone.
>
> **Done so far:** `pwart_notes`, an editor for notes with scrolling, selections, input methods and frosted glass. It showed that hosts need to convert between text and positions (`position_of`, `index_at`), and that choosing fallback fonts is the hardest part of a host. A page of HTML followed later, see [A first page](#a-first-page).

## M5. Layers and blending

- `save_layer`, a texture pool, group opacity.
- Porter-Duff through blend state; `Multiply`, `Screen`, `Overlay` and the remaining CSS modes.

**Write by hand:** render pass splitting, blend formulas.

**Done when:** opacity on a group of overlapping shapes differs from opacity on each shape, as expected; nested layers match the CPU.

## M6. Strokes

- Joins, caps, miter limit, dashes.
- Stroking in local space, correct under non-uniform scale.

**Write by hand:** the entire stroker.

**Done when:** the hard cases have their own scenes: cubics with cusps, zero-length segments, 180-degree turns, open and closed contours, dashes across corners.

## M7. Shadows and filters

- Box shadows computed directly in the shader, including spread and inset.
- Two-axis Gaussian blur, downsampling first for large sigmas.
- `drop-shadow`, color matrix, backdrop filter.

**Write by hand:** box shadows, the blur kernel.

**Done when:** blurs are centered with no half-pixel shift; layer edges do not darken.

## M8. Performance and mobile

- Measurements: CPU time per step, GPU timestamps, draw call count, upload volume. Results are in [performance](performance.md).
- Tile cache, damage tracking, scrolling without redrawing old content.
- Hostile content: limits per frame for the work on paths and for the memory of layers.
- Images that are shrunk to less than half their size no longer skip pixels.
- Recovery after device loss.

**Write by hand:** the tile cache and its invalidation.

**Done when:** scrolling a long page on the development machine holds the display's refresh rate, backed by measurements; a blinking cursor redraws only its own area; the viewer runs on an iOS and an Android device, with measurements.

**Open:** iOS and Android. Mobile GPUs render in tiles, so switching render targets and reading the backdrop cost much more than on desktop. Also not limited yet: how long the GPU takes for hostile pictures.

## Backends

Independent of the milestones, one at a time. The renderer reaches the GPU only through `pwart_hal`, and each graphics API has a crate that implements it.

| Backend | Status |
|---|---|
| `wgpu` | Works. All tests on macOS |
| Metal | Works. All tests on macOS, never run on iOS |
| Vulkan | Reserved: `crates/pwart_vulkan` says what is needed |
| Direct3D 12 | Reserved: `crates/pwart_d3d12` |
| OpenGL | Reserved: `crates/pwart_gl`. Needs a renderer that can do without storage buffers |

**Write by hand:** the backends, including memory management and barriers.

**Done when:** all tests of `pwart_gpu` pass on it, with the same tolerances.

## M9. Paths in compute shaders

- Sort the edges of paths into tiles and compute coverage on the GPU.
- Choose between CPU mask and compute automatically by size.

**Write by hand:** the tiling algorithm, prefix sums.

**Done when:** it matches the CPU within tolerance and beats CPU masks on at least one group of realistic scenes. If it is not faster, record the result and keep CPU masks.

**Result:** at most 2 of 255 off for 120 random paths, and faster for every size from 100 pixels on. See [performance](performance.md#paths-cpu-and-compute-shaders).

## M10. Going deeper, following Skia

Pick by interest, in no particular order.

Done:

- Union, intersection and difference of paths.
- Layers with a 4×4 matrix for CSS 3D.
- Wide gamut and HDR, for everything but images with more than 8 bits, and windows on systems other than macOS.
- Programs for paints, similar to SkSL.
- Variable fonts, and color fonts with `COLR` tables.
- Reference images, a fuzzer, limits for the GPU, and an error instead of a crash when memory runs out.

Open:

- A C ABI, then bindings for languages such as Swift, Kotlin and JavaScript. The Rust API has been reviewed for this, see [stability](api.md#stability). Now that a page has been drawn, nothing stands in the way.

## A first page

`pwart_page` tests the library with a real page: HTML and CSS, layout, and drawing with the public API of pwart. It is not a part of the library and not the start of a browser, so what is missing below is not planned.

- **HTML:** repairs missing tags as browsers do. Entities, images as PNG files next to the page.
- **CSS:** the cascade with selectors for tags, classes, ids, attributes, children and `:nth-child`. Colors, fonts, borders, corners, shadows, linear gradients, opacity.
- **Layout:** blocks with overlapping margins, lines of text with inline elements and inline blocks, lists, flexbox.
- **Missing:** scripts, links that work, the network, tables, `position`, `float`, grid, `@media`, variables, `calc`, percentages for heights, right-to-left text, forms.

It was compared with Chrome on macOS, with two pages at a scale of 2. All lines break at the same words. At first, 1.0% of the pixels in the example differed by more than 1/8, and 1.2% in a page without a style sheet. Nearly all of them are at the edges of letters. The numbers in the tests for layout are those of Chrome as well.

What it showed about pwart:

- The API was sufficient: every box of CSS is one or two commands.
- `FontFace::has_char` is false for letters that a font can put together, such as "ồ" in Menlo. Programs that only ask that switch to another font in the middle of a word.
- Text was thinner than in Chrome on macOS. `Stroke::with_fill` and `text::macos_smoothing` solve that, see [D34](decisions.md#d34-bolder-text-is-a-stroke-that-fills). The example now differs in 0.5% of its pixels.
- There was no way to make a slanted font from a normal one, for families that lack one. `FontFace::with_slant` does it, by the same angle as Chrome.
- Emoji of Apple were 1/8 of the font size higher than in Chrome. macOS lowers them, and nothing in the font says so. `FontFace` now does the same, and knows the font by its name.

## Deliberately postponed

- **LCD text:** see [D7](decisions.md#d7-grayscale-aa-no-lcd-subpixel-rendering).
- **Multithreaded rendering:** M8 did not find a need for it. The CPU takes 0.05 ms for most frames while scrolling, and 1 to 2.5 ms after a change.
- **WebGL2 and other GPUs without storage buffers:** see [D9](decisions.md#d9-data-in-tables-instances-hold-only-indices).
