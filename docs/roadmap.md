# Roadmap

Milestones are ordered by dependency and carry no dates. A milestone is done when all its completion criteria are met and [parity](parity.md) is updated.

**Write by hand** items are the core parts worth writing yourself. The rest can be done with tools or adapted from examples. Reading for each milestone is in [learning](learning.md).

**Current:** M0. The scaffold is done; the two shaders under Write by hand remain.

## M0. Scaffold and first pixels

- Cargo workspace with the crates from [architecture](architecture.md); CI runs build, test, clippy and fmt.
- The viewer opens a window, clears the background, and handles resize and DPI.
- Render to a texture, read it back to the CPU and save a PNG. Every later image test needs this. Note that `bytes_per_row` must be a multiple of 256.

**Write by hand:** a triangle, then a rect given in pixel coordinates. Look for `TODO(M0)` in `crates/pwart_gpu/src/shaders/`:

1. `triangle.wgsl`, checked by the test `triangle_is_visible`.
2. `rect.wgsl`, checked by the test `rect_covers_exactly_its_pixels`.

```bash
cargo test -p pwart_gpu --test m0 -- --include-ignored
```

**Done when:** both tests pass and their `#[ignore]` is removed.

## M1. Canvas, Picture and batching

- Geometry, color, `Canvas`, `Picture`, `save`/`restore`/`concat`.
- CPU renderer for rects; a tool for comparing CPU and GPU images.
- Instanced draws with transform and paint tables.

**Write by hand:** `Affine`, bounds after a transform, the batching algorithm.

**Done when:**
- 10,000 rects with the same blend mode fit in one draw call.
- Randomized test: rendering with and without batching gives identical images.

## M2. CSS boxes

- Rrects with separate radii per corner, `draw_drrect`, borders.
- Linear, radial and conic gradients. Images and tile modes.
- Rect clips and a single rrect clip.

**Write by hand:** the rrect SDF and its AA, radius normalization, gradients.

**Done when:** rrects stay sharp under non-uniform scale, rotation and skew; gradients to `transparent` have no gray tint.

## M3. Path fill on the CPU

- `Path`, `PathBuilder`, quad and cubic flattening.
- `NonZero` and `EvenOdd` fill with area coverage.
- Mask atlas, path clips, nested rrect clips.

**Write by hand:** flattening, coverage accumulation, the atlas packer.

**Done when:** a self-intersecting star is correct under both rules; atlas slots do not bleed into each other; fuzzing finds no panics.

A `font-rs`-style accumulation buffer sums signed areas, so it does not handle `NonZero` correctly when contours overlap. General fills need to track winding per scanline.

## M4. Text

- Font reading, shaping, outlines, a glyph cache with subpixel positions.
- Color emoji, at least as bitmaps.
- Choose a library for finding system fonts and record it in [decisions](decisions.md).

**Write by hand:** the glyph cache, the atlas page eviction policy.

**Done when:** `Tiếng Việt: ẫ ợ ỹ` renders correctly in both precomposed (NFC) and decomposed (NFD) form; scrolling a page of text does not rasterize existing glyphs again.

> **Browser integration point.** After M4 there are boxes, images and text. Connect to layout and render a static HTML page right here, so real needs decide the order of the following milestones.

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

## M8. Performance for the browser

- Measure first: CPU time per step, GPU timestamps, draw call count, upload volume.
- Tile cache, damage tracking, scrolling without redrawing old content.
- Recovery after device loss.

**Write by hand:** the tile cache and its invalidation.

**Done when:** scrolling a long page on the development machine holds the display's refresh rate, backed by measurements; a blinking cursor redraws only its own area.

## M9. Paths in compute shaders

- Split paths into tiles and compute coverage on the GPU.
- Choose between CPU mask and compute automatically by size and how often the path changes.

**Write by hand:** the tiling algorithm, prefix sums.

**Done when:** it matches the CPU within tolerance and beats CPU masks on at least one group of realistic scenes. If it is not faster, record the result and keep CPU masks.

## M10. Going deeper, following Skia

Pick by interest, in no particular order:

- PathOps: union, intersection and difference of paths.
- Compositing layers with a 4×4 matrix for CSS 3D.
- Wide gamut and HDR.
- User-written shaders, similar to SkSL.
- Variable fonts, COLRv1 color fonts.
- A backend that calls Metal directly.

## Deliberately postponed

- **LCD text:** see [D7](decisions.md#d7-grayscale-aa-no-lcd-subpixel-rendering).
- **Multithreaded rendering:** waiting for the measurements in M8.
- **WebAssembly, mobile:** not part of the current needs.
