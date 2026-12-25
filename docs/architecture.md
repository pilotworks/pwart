# Architecture

This document describes the target design. See [parity](parity.md) for what actually exists. The reasoning behind the choices is in [decisions](decisions.md).

## Crates

| Crate | Responsibility | Internal dependencies |
|---|---|---|
| `pwart_core` | Geometry, color, `Path` and combining them, `Program`, `Paint`, `Image`, `Font`, `GlyphRun`, `GlyphSource`, `Canvas`, `Picture` | none |
| `pwart_raster` | Flattening, fill, stroke, coverage masks, CPU renderer. The GPU renderer uses its masks and glyph placement too | `core` |
| `pwart_text` | Font reading, shaping, glyph outlines, emoji bitmaps | `core` |
| `pwart_gpu` | Pass splitting, batching, atlas, shaders. Works with any backend | `core`, `raster`, `hal` |
| `pwart_hal` | The trait `Backend`: what the renderer needs from a graphics API | none |
| `pwart_wgpu` | Backend on top of `wgpu` | `hal` |
| `pwart_metal` | Backend that calls Metal | `hal` |
| `pwart_vulkan`, `pwart_d3d12`, `pwart_gl` | Reserved for more backends, no code yet | none |
| `pwart` | Gathers the public API | all of the above |
| `pwart_testing` | Scenes and their reference images, a long page, fonts, random pictures, image comparison, a backend that checks commands, not published | `core`, `text`, `hal` |
| `pwart_fuzz` | Looks for input that causes trouble, not published | all libraries, `testing` |
| `pwart_notes` | A small program for notes, to use the API like any other host, not published | `pwart`, `host` |
| `pwart_page` | Shows an HTML file: parser, styles, layout, painting, not published | `pwart`, `host`, `testing` |
| `pwart_host` | Windows and system fonts for the programs here, not published | `pwart` |
| `pwart_web` | The scenes and the long page in a browser, not published | `pwart`, `testing` |
| `pwart_bench` | Measures frames on the CPU and the GPU, not published | `pwart`, `testing` |
| `pwart_viewer` | `winit` app for viewing scenes, not published | `pwart`, `host`, `testing` |

Dependencies go one way only. `pwart_core` does not know the GPU exists, so the browser can build and test display lists without one. `pwart_gpu` does not know which graphics APIs exist, see [Backends](#backends).

Renderers do not know about font files. `pwart_core` defines the trait `GlyphSource`: give me the outline of this glyph, or an image of it at about this size. `Font` is a handle to such a source, so `Picture` can hold glyph runs without `core` depending on `pwart_text`, and hosts can plug in their own glyphs.

Glyphs in several colors are `Picture`s of their own, which `Canvas` copies into the one being recorded. See [D28](decisions.md#d28-color-glyphs-are-pictures).

Outlines are plain `Path`s. Turning them into pixels is the job of `pwart_raster`, so text and paths share one rasterizer and one cache.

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

Step 2 begins with a cheap estimate of where a command can have an effect (`op_bounds`). On a long page, nearly all commands end there. With tiles, all of this only happens for the parts that are not up to date, see [Tiles](#tiles).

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
stops:      [color + offset], and the instructions and numbers of programs
rrects:     [rect + 4 elliptical radii], used by shapes and by clips
clips:      [rrect or mask id + device-to-local transform + id of the parent clip]
masks:      [device rect + position in the atlas]
shadows:    [ids of two rrects + sigma]
```

These are seven of the eight storage buffers that WebGPU guarantees per shader stage. After one more, tables have to share a buffer.

As a result, changing the transform, the color, the gradient, the shape or the clip does **not** break a batch. A batch breaks only when the kind of blending, the texture or the layer changes. Shapes without an image fit into any batch.

A gradient always looks the same in its canonical space: linear runs along x from 0 to 1, radial is the unit circle, conic starts on the x axis. The matrix takes care of the rest.

## Pipelines

Keep the number of pipelines small and fixed:

| Pipeline | Draws | Exists |
|---|---|---|
| `shape` | Rects, rrects, borders, and masks from the atlas, filled with a color, a gradient, an image or a finished layer; box shadows | yes |
| `filter` | The passes that filters are made of: blur, shrink, enlarge, shadow, color matrix | yes |
| `tiles` | Finished tiles, all in one draw call | yes |

`shape` has 14 variants. Seven are for blending: one for each mode that hardware can do, and one for all the others. Each of them exists twice, because rare kinds of paints have their own shader: programs, layers in space, gradients between two circles, and images that are converted from another color space. See [D30](decisions.md#d30-interpret-programs-instead-of-compiling-them). All of them are created when the renderer is initialized, to avoid stutter from compiling shaders mid-run. Why `shape` handles all paints is in [D11](decisions.md#d11-one-shader-for-every-shape-and-paint).

## Backends

```text
pwart_gpu ──uses──> pwart_hal::Backend <──implement── pwart_wgpu, pwart_metal, ...
```

`Renderer<B: Backend>` is compiled once for each backend, so the layer costs nothing at run time. Skia does the same job with virtual functions.

The trait only has what the renderer uses: buffers, textures, groups of resources, pipelines, render passes, copies. Three rules make it fit all modern APIs:

- **A write replaces the whole buffer.** Metal, Vulkan and Direct3D let the CPU change memory that the GPU is reading. A backend can answer every write with other memory, and nobody has to wait.
- **Writes come before the commands that use them**, and submissions happen in order. Backends for Vulkan and Direct3D can derive all barriers from that.
- **Shaders are written once, in WGSL.** Every backend translates them with `naga`.

Windows are not part of the trait. Getting an image to draw into and showing it works differently everywhere, and belongs to the host. A backend can wrap a texture that the host got from its window.

To add a backend, implement the trait in the crate reserved for it. Its documentation lists what is special about that API. Then add a file like `crates/pwart_gpu/tests/metal.rs`, which runs all tests of the renderer on it.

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

The bounds of all clips are intersected on the CPU as well. They cull commands that cannot be visible and keep batch bounds tight. Clips that contain a shape completely are left out of its chain. See [D12](decisions.md#d12-nested-clips-form-a-chain-in-the-shader) for the trade-off.

## Images

- `Image` stores premultiplied pixels and has a unique id. Small ones go into the atlas. Larger ones get a texture of their own when a visible command first uses them; it is freed on the first frame after the last `Image` handle is gone, and using different ones splits batches.
- Images that are shrunk to half their size or less are replaced by a smaller copy of the part that is used, see [D23](decisions.md#d23-shrink-images-on-the-cpu-instead-of-using-mipmaps). Only the copy goes to the GPU.
- Texels are read with `textureLoad` and filtered in the shader, see [D13](decisions.md#d13-filter-images-in-the-shader-instead-of-with-a-sampler).

## Paths

Paths are rasterized into coverage masks, placed in the atlas, and drawn as quads that read one texel per pixel. The CPU makes small masks, a compute shader large ones. The CPU version remains the reference.

**Flattening.** Curves become lines that stray at most 0.025 device pixels, so control points must be transformed first. Lines cut every bend slightly short, and a looser tolerance would visibly shrink small circles.

**Coverage.** Exact areas for any path, also when it crosses itself:

1. Cut each row of pixels into horizontal bands, at every end of an edge and at every crossing. Inside a band, edges have a fixed order from left to right.
2. Walk along that order and count windings. An edge matters only if the fill rule says that one side is inside and the other is not.
3. Add the area to the right of each such edge, as differences between neighboring pixels. A running sum then gives the coverage of the row.

Crossings are found by comparing the order at the top and at the bottom of a band: the first one is always between neighbors. Bands are never thinner than 1/1024 of a pixel, and corners are rounded to the same steps, so the number of bands per row is limited. With more than about a thousand edges in one row, bands get higher still. This bounds the work for hostile paths.

**On the GPU.** The CPU still flattens curves and builds strokes, but then only sorts the edges into tiles of 16 pixels (`tiles.rs` in `pwart_raster`). A tile gets the edges inside of it, the winding number at its top left corner, and the places where edges cross its left side. Two prefix sums do that: one over the number of edges, which says where those of each tile begin, and one over the changes of the winding number along each row of tiles.

A compute shader (`coverage.wgsl`) then handles every tile on its own. It adds up the exact area to the right of each edge, which gives the average winding number of a pixel. That is the coverage as long as the pixel only has two winding numbers, one apart. Where a path crosses or repeats itself, there can be more. The shader notices, and measures 64 rows inside of that pixel instead.

The result goes from a buffer into the atlas, so nothing after that knows who made a mask. Tiles with more than 64 edges are too much for the shader, and the CPU takes over the whole mask.

**Cache.** A mask is found again by path id, fill rule, stroke, matrix, subpixel position and the rasterized region. Moving by whole pixels changes none of them. Paths up to 1024 pixels are rasterized as a whole, larger ones in cells of that size, counted from the origin of the path. Scrolling then only adds cells, and each one always looks the same. Clips need a single mask, so large ones are cut to the visible part.

**Crossings that do not matter.** Where many pieces overlap, as in strokes, nearly all crossings are deep inside. The rasterizer looks an eighth of a pixel ahead: if the outline consists of the same edges there, everything in between is skipped.

**Limits.** Every step is counted, and a frame may only take so many, see [D24](decisions.md#d24-limit-work-by-counting-not-by-time).

## Strokes

A stroke is turned into an area that the path rasterizer fills. The usual way is to trace its outline, which is hard to get right where the pen is wider than a curve is tight, and at cusps. Here, a stroke is instead put together from many small convex pieces: one for each bit of the line, one for each join and one for each cap. All pieces wind the same way, so the non-zero rule gives exactly their union, however they overlap. The rasterizer already handles overlaps, so nothing else is needed. Edges that two neighboring pieces share cancel out and are left out.

- **Curves** are cut into bits that are flat enough and turn little enough for the round edge of the stroke to stay within the tolerance. Each bit covers the area between the pen at its beginning and at its end, at right angles to the true curve. Butt caps are therefore cut correctly, and wide strokes stay smooth.
- **Tight turns.** On the inner side of a curve that is tighter than the pen, a piece folds over. Its two halves then wind in opposite ways and are drawn separately, or they would cancel out other pieces.
- **Cusps.** A bit that still turns too much after ten halvings goes straight, with round joins at both ends.
- **Space.** Pieces are made in local space and transformed last, because a non-uniform scale distorts the pen. Only the number of bits depends on the scale on screen. Flattening for fills is the other way round.
- **Dashes** cut the list of bits by length, before any pieces are made.
- **Hostile strokes.** Pieces outside of the visible region are left out before they cost anything. After half a million edges, round shapes become coarse.
- **Boxes** are the most common strokes, and a stroke with circular or pointed corners is just the area between two rrects. The canvas records those as `DrawDRRect`, which needs no mask at all.

## Text

```text
string + font ──shaping──> glyph ids + positions ──> outline ──> mask ──> atlas ──> quad
   (host calls pwart_text)                          └────────── renderer ──────────┘
```

- Canvas takes **positioned glyphs**, not strings. Font selection, bidi, line breaking and alignment belong to the host's layout.
- A glyph is a path with a stable id, scaled by the font size. Rounding its position to a quarter pixel along the line, and to a whole pixel across, means that every letter needs at most four masks per size. The mask cache then finds them like any other path, and scrolling text rasterizes nothing.
- The CPU and the GPU renderer share this placement (`place_glyphs` in `pwart_raster`), because it is part of what drawing glyphs means.
- Under rotation or skew, the transformed outline is rasterized; masks are never rotated.
- Grayscale antialiasing, no hinting, no LCD subpixel rendering.

**Emoji** come as bitmaps in a few sizes (`sbix`, `CBDT`). `pwart_text` takes the smallest one that is large enough and halves it until it is less than twice the size on screen, because bilinear filtering alone would skip pixels. The result is drawn like any image. `COLR` fonts need none of this: their glyphs are pictures.

## Atlas

Two texture arrays, all of whose pages are bound at once, so nothing in them splits a batch:

| Atlas | Format | Holds | Page size | Budget |
|---|---|---|---|---|
| Masks | `R8Unorm` | Paths and glyphs | 2048 | 64 MiB |
| Small images | `Rgba8Unorm` | Images up to 256 pixels per side, such as emoji and icons | 1024 | 64 MiB |

- Both use the same bookkeeping, `SlotCache`, which is plain CPU code. `Atlas` only copies the pixels.
- Slots are packed into rows of similar height. They need no border: texels are read with `textureLoad`, and filtering happens in the shader, limited to the slot.
- A page grows if a single slot needs more room. Growing copies the old contents, so existing slots stay valid.
- **Eviction** works by page. When the budget is used up, the page that was used least recently is emptied and filled again. Pages that the current frame uses are never touched, so a very busy frame may exceed the budget. The extra memory is given back once it is no longer needed.

## Layers and blending

`save_layer` draws its content into a texture of its own, which is then drawn like an image. It is needed when opacity applies to a whole group, when a blend mode must apply to the group as a whole, or for masks and filters.

**Order.** The planner keeps one list of batches per open layer. A layer is finished at its `restore`, so layers end up in a list where every one comes after those inside it, and the target comes last. The renderer simply works through that list. Layers therefore never interrupt the pass of the layer around them, which matters on mobile GPUs. The price is that all layers with the same parent exist at the same time. When that would take too much memory, the parent is drawn with those that are finished, and continued in another pass later.

**Coordinates** stay in device pixels everywhere. Each layer only has an origin, which the shader subtracts at the very end. Masks and cached glyphs work the same inside and outside of layers.

**Size.** A layer is as large as its content, cut off by its bounds and by the clips around it. Modes that also change empty pixels, such as `DstIn`, need everything the clips allow. Textures are rounded up to multiples of 128, reused within a frame once their parent is finished, and dropped after 30 unused frames.

**Shortcuts.** A layer with a single shape, no bounds and no clips inside is drawn directly with the combined alpha. Layers that cannot be seen are skipped with everything in them.

**Blending.** Six modes are done by the hardware: those where fading the source by the coverage gives correct edges. For all others, the shader reads the pixel below and computes the final color. A shader cannot read the texture it draws into, so the pass ends, the affected area is copied, and a new pass begins. Commands that do not overlap share a copy, even with different modes.

**Layers in space** are drawn flat, in pixels of their own that have nothing to do with those of the screen. `layer3d.rs` in `pwart_raster` decides how many there are and where they end up, for both renderers. The shader then goes back from each device pixel to its place in the layer, with a 3 x 3 matrix and a division. For the search for changes, everything in such a layer changes all of it.

If the target itself cannot be copied, the picture is drawn into a layer that stands in for it.

## Shadows and filters

**Box shadows** are drawn by the `shape` pipeline, without any texture. Along a horizontal line, a blurred interval has an exact formula with the error function. The shader cuts the shape into 16 strips within three standard deviations of the pixel, moves the ends of each strip along the round corners, and adds them up with their exact weights. Plain rects need only one multiplication of two such intervals. Shadows therefore share batches with everything else.

A pixel is an area, not a point. Averaging over it is a blur of its own with a variance of 1/12, which is added to that of the shadow. Without this, shadows with a sigma below one pixel would be too sharp.

**Filters** become a list of passes while planning, in `filters.rs`. For each filter, going backwards from what the clips show, the planner works out which pixels are needed. The layer is enlarged by the same amount, because things outside of the screen can be blurred into it. `layer_region` is shared by both renderers, since a difference of one pixel would be visible.

**Blur.** One pass along x, one along y. The pixel itself is in the middle of an odd number of samples, so nothing moves by half a pixel. Samples outside of the layer are transparent and still count, and colors are premultiplied, so edges fade without getting darker.

For a sigma above 3.5 pixels, the image is shrunk by 2, 4, 8 or more. All but the last halving average blocks of pixels, the last one uses the weights 1, 3, 3, 1. The small image is blurred with a sigma of about 1.6 to 3.5 and enlarged with a quadratic B-spline. Shrinking and enlarging are blurs as well. Variances add up, so theirs are subtracted from the one in the middle, and the total is what was asked for. Blocks begin at multiples of their size in device space, so the result does not depend on which part of a layer is drawn.

Intermediate results have 16-bit floats per channel. With 8 bits, wide and faint shadows would show steps.

**Backdrop filters** interrupt the pass like blend modes do: the area below the shape is copied, filtered, and drawn with `Src` through the same path as those modes. The planner treats all of the area as touched, not just what the clips show, because all of it is read.

## Tiles

`render_tiled` cuts a picture into tiles of 512 pixels and keeps those that were drawn, all in one texture array. A frame then does this:

1. **Compare.** If the picture is a new one, `damage.rs` finds out what is different, for every tile that exists. See [D22](decisions.md#d22-find-changes-by-comparing-commands).
2. **Place.** Every visible tile gets a layer of the texture, the least recently used first. There is room for twice as many as are visible.
3. **Draw** what is not up to date. Neighboring areas are joined, because each one means going through the picture again. They are drawn into a scratch texture and copied, so nothing has to be erased first, and filters can see what is around them.
4. **Put down** all visible tiles with one draw call.

Tiles are in the coordinates of the picture, not of the target. Scrolling changes nothing but where they are put down.

**Backdrop filters** read pixels that may belong to other tiles, or be out of view. The drawn area grows until it contains everything they read, and a change below a filter counts as a change of all of it.

## Browser integration

The browser is one host among others. This section shows how the first one uses pwart; nothing here is special-cased in the library.

```text
DOM + CSS → layout → paint → one Picture per scroll container → pwart
```

- The browser handles stacking contexts and `z-index`, then emits commands in final paint order.
- Each scroll area should be its own `Picture` with its own `TileCache`. Scrolling only changes where it is put down, with no need to record again. Things that stay in place, such as a header, belong into another picture on top.
- Hit testing belongs to the browser, because it needs to know the DOM.

## Errors and device loss

- Bad input: skip the command or normalize it as described in the [API](api.md); do not panic.
- Lost device: `Backend::is_lost` tells, and a new renderer can draw the same `Picture` again, because every GPU resource can be made from CPU-side data.
- Running out of GPU memory: the frame fails, all caches are freed, and the next frame starts over. See [D32](decisions.md#d32-memory-runs-out-with-an-error-not-a-crash).
