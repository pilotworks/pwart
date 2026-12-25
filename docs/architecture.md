# Architecture

This document describes the target design. See [parity](parity.md) for what actually exists. The reasoning behind the choices is in [decisions](decisions.md).

## Crates

| Crate | Responsibility | Internal dependencies |
|---|---|---|
| `pwart_core` | Geometry, color, `Path`, `Paint`, `Image`, `Font`, `GlyphRun`, `Canvas`, `Picture` | none |
| `pwart_raster` | Flattening, fill, stroke, coverage masks, CPU renderer. The GPU renderer uses its masks too | `core`, `text` |
| `pwart_text` | Font reading, shaping, glyph outlines | `core` |
| `pwart_gpu` | Pass splitting, batching, atlas, shaders, `wgpu` | `core`, `raster`, `text` |
| `pwart` | Gathers the public API | all of the above |
| `pwart_testing` | Scenes, random pictures, image comparison, not published | `core` |
| `pwart_viewer` | `winit` app for viewing scenes, not published | `pwart`, `testing` |

Dependencies go one way only. `pwart_core` does not know the GPU exists, so the browser can build and test display lists without one.

`Font` in `pwart_core` is only a handle: the bytes of the font file, a face index and an id. `Picture` has to hold `GlyphRun`, so this type must live in `core`; placing it in `pwart_text` would make the two crates depend on each other. Reading and validating the font contents belongs to `pwart_text`.

`pwart_text` only returns outlines, as `Path`. Turning an outline into pixels is the job of `pwart_raster`, so text and paths share one rasterizer.

## The life of a frame

```text
1. Record    Canvas → Picture                         (any thread)
2. Resolve   walk commands, compute transform + clip + bounds, drop off-screen commands
3. Prepare   rasterize missing glyphs/paths, pack them into the atlas
4. Plan      split into render passes by layer
5. Batch     merge commands with the same pipeline into instanced draws
6. Encode    upload buffers/textures, record render passes, submit
```

Steps 2 to 5 are pure CPU code that returns data, so they can be unit tested without a GPU.

## Coordinate spaces

| Space | Description |
|---|---|
| Local | Coordinates passed in by the user, before the transform |
| Device | Physical pixels of the target, origin at the top-left, y pointing down |
| Atlas | Texels in the atlas texture |
| NDC | Appears only in the last line of a vertex shader |

Pixel centers are at `(x + 0.5, y + 0.5)`. The renderer knows nothing about DPI: the host puts the scale into the root matrix. The renderer also never snaps edges to pixels, because that affects layout and therefore belongs to the browser.

## Display list

A `Picture` consists of an array of commands and shared data tables:

```text
ops:        [Save, Concat(t0), ClipRRect(..), DrawRRect(r0, p3), DrawGlyphs(g0, p1), Restore, ...]
paints:     [p0, p1, ...]
paths:      [Arc<Path>, ...]
glyph_runs: [g0, ...]
```

Optimizations such as culling, batching and caching all need to see many commands at once, which is why commands are recorded before anything is drawn.

## Data on the GPU

Each basic shape is one instance of a quad. Instances stay small and point into tables held in storage buffers:

```text
instance:   rect, device clip rect, ids of: transform, paint, clip, outer rrect, inner rrect
transforms: [Affine + its inverse + local units per device pixel]
paints:     [color | gradient | image, reduced to a matrix into a canonical space]
stops:      [color + offset]
rrects:     [rect + 4 elliptical radii], used by shapes and by clips
clips:      [rrect or mask id + device-to-local transform + id of the parent clip]
masks:      [device rect + position in the atlas]
```

As a result, changing the transform, the color, the gradient, the shape or the clip does **not** break a batch. A batch breaks only when the blend state, the image or the render target changes. Shapes without an image fit into any batch.

A gradient always looks the same in its canonical space: linear runs along x from 0 to 1, radial is the unit circle, conic starts on the x axis. The matrix takes care of the rest.

## Pipelines

Keep the number of pipelines small and fixed:

| Pipeline | Draws | Exists |
|---|---|---|
| `shape` | Rects, rrects, borders, and masks from the atlas, filled with a color, a gradient or an image; later glyphs and box shadows | yes |
| `composite` | Layer compositing and advanced blend modes | M5 |
| `blur` | Gaussian blur along two axes | M7 |

Each pipeline has a few variants by blend state. All of them are created when the renderer is initialized, to avoid stutter from compiling shaders mid-run. Why `shape` handles all paints is in [D11](decisions.md#d11-one-shader-for-every-shape-and-paint).

## Antialiasing

- **SDF shapes:** the fragment shader computes the distance to the edge in device pixels, then `coverage = clamp(0.5 - distance, 0, 1)`. The quad is expanded by one pixel so the edge is not cut off. When the transform has a non-uniform scale or skew, the distance must be divided by the length of the SDF's gradient; using the local distance directly makes edges too blurry or too hard. That length is computed once per transform on the CPU (`Affine::row_lengths` of the inverse).
- **Rounded corners** use `|p / radius| - 1`, which is zero on the ellipse, divided by the length of its gradient in device space. This is the exact distance for circles and a close estimate near the edge of any other ellipse. The result is combined with the rect formula below by taking the smaller coverage.
- The fragment shader gets its local position by mapping the pixel center back through the inverse transform. Interpolating it across the quad loses precision when the shape is huge, as page backgrounds are.
- **Plain rects** do better than a single distance: for each axis, take how much of a one-pixel interval lies between the two parallel edges, then multiply both axes. This is the exact area when the rect is axis-aligned, so a line 0.2 pixels wide gets 20% coverage instead of up to 60%. Under rotation it is an approximation, see [testing](testing.md#measured-accuracy).
- **Paths and glyphs:** the CPU computes the exact covered area for each pixel.

Coverage multiplies the premultiplied color, like alpha. A known consequence: two shapes sharing an edge that is not on a pixel boundary show a faint seam. Skia's coverage-based AA has the same artifact. The browser avoids it by snapping box edges to pixels.

## Batching

For a new command, walk backwards from the last batch:

```text
for each batch, newest to oldest:
    if compatible with the command        → append to that batch, done
    if its bounds intersect the command   → stop, create a new batch at the end
none found                                → create a new batch at the end
```

This is correct because a command only ever jumps over batches it does not touch. Overlap within a batch is fine: the GPU blends instances in order.

The bounds used for this comparison must include the expansion for AA, strokes and blur. At most 32 batches are searched, to avoid O(n²) cost. Afterwards a counting sort groups the instances by batch while keeping their order.

Later, opaque shapes could be drawn front to back with a depth buffer to reduce overdraw. Do this only once overdraw is measured to be a problem.

## Clips

The clip stack supports intersection only. When resolving:

1. Rects that are axis-aligned in device space are merged into one device rect, stored in the instance.
2. Every other rect or rrect becomes an entry in the `clips` table that points to the clip around it. The fragment shader walks this chain and multiplies the coverages. Any depth works, and changing clips does not break a batch.
3. Paths join the same chain, with a mask from the atlas instead of an rrect.

The bounds of all clips are intersected on the CPU as well. They cull commands that cannot be visible and keep batch bounds tight. See [D12](decisions.md#d12-nested-clips-form-a-chain-in-the-shader) for the trade-off.

## Images

- `Image` stores premultiplied pixels and has a unique id. Its texture is uploaded when a visible command first uses it, and freed on the first frame after the last `Image` handle is gone.
- Texels are read with `textureLoad` and filtered in the shader, see [D13](decisions.md#d13-filter-images-in-the-shader-instead-of-with-a-sampler).

## Paths

Paths are rasterized into coverage masks on the CPU, placed in the atlas, and drawn as quads that read one texel per pixel. From M9 on, a compute shader may take over for paths that are large or change every frame. The CPU version remains the reference.

**Flattening.** Curves become lines that stray at most 0.025 device pixels, so control points must be transformed first. Lines cut every bend slightly short, and a looser tolerance would visibly shrink small circles. Strokes (M6) are the opposite: build the outline in local space and then transform it, because a non-uniform scale distorts the pen.

**Coverage.** Exact areas for any path, also when it crosses itself:

1. Cut each row of pixels into horizontal bands, at every end of an edge and at every crossing. Inside a band, edges have a fixed order from left to right.
2. Walk along that order and count windings. An edge matters only if the fill rule says that one side is inside and the other is not.
3. Add the area to the right of each such edge, as differences between neighboring pixels. A running sum then gives the coverage of the row.

Crossings are found by comparing the order at the top and at the bottom of a band: the first one is always between neighbors. Bands are never thinner than 1/1024 of a pixel, which bounds the work for hostile paths.

**Cache.** A mask is found again by path id, fill rule, matrix, subpixel position and the rasterized region. Moving by whole pixels changes none of them. Paths up to 1024 pixels are rasterized as a whole, larger ones only where they are visible, which means that scrolling makes them again.

## Text

```text
string + font ──shaping──> glyph ids + positions ──> outline ──> mask ──> atlas ──> quad
   (browser calls pwart_text)                       └────────── renderer ──────────┘
```

- Canvas takes **positioned glyphs**, not strings. Font selection, bidi, line breaking and alignment belong to the browser's layout.
- Cache key: font, variation, device size, glyph id, subpixel position along x (4 steps). The y position is rounded when text is horizontal.
- Glyphs too large for the atlas are drawn as regular paths.
- Under rotation or skew, rasterize the transformed outline instead of rotating the bitmap.
- Grayscale antialiasing. No LCD subpixel rendering.

## Atlas

- One `R8Unorm` texture array for coverage. All pages are bound at once, so masks never split a batch. A second kind, `Rgba8Unorm`, follows in M4 for emoji.
- Pages have 2048 pixels per side, or more if a single mask needs it. Growing copies the old contents, so existing slots stay valid.
- Slots are packed into rows of similar height. They need no border: masks line up with device pixels and are read with `textureLoad`, so nothing is ever filtered.
- Slots handed out during a frame are never moved or freed until its end. When the pages exceed 64 MiB, the next frame starts over with an empty atlas. M4 replaces this with real eviction.

## Layers and blending

`save_layer` draws its content into a temporary texture and composites it back. It is needed when opacity applies to a whole group, when there is a filter, or when a blend mode must apply to the group as a whole.

- Temporary textures come from a pool, sized to the intersection of the bounds and the clip.
- Optimization: for a layer that has only opacity and contains a single command, multiply the alpha directly into that command.
- Porter-Duff blending uses the hardware blend state. Modes such as `Multiply` or `Overlay` need to read the backdrop, so the pass has to end and the backdrop region has to be copied into a texture. This is expensive and always breaks the batch.

## Browser integration

The browser is one host among others. This section shows how the first one uses pwart; nothing here is special-cased in the library.

```text
DOM + CSS → layout → paint → one Picture per scroll container → pwart
```

- The browser handles stacking contexts and `z-index`, then emits commands in final paint order.
- Each scroll area should be its own `Picture`. Scrolling only changes the transform used to draw it, with no need to record again.
- The tile cache and damage tracking in M8 rely on `Picture` being immutable.
- Hit testing belongs to the browser, because it needs to know the DOM.

## Errors and device loss

- Bad input: skip the command or normalize it as described in the [API](api.md); do not panic.
- Out of memory or a lost device: `render` returns `Err`. Every GPU resource must be recreatable from CPU-side data, so a new renderer can draw the same `Picture` again.
