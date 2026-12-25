# Design decisions

Each entry records the choice, the reasoning, the cost and when to revisit it. When a decision changes, edit the existing entry and add the date; do not delete the original reasoning.

## D1. Use `wgpu` instead of calling Metal/Vulkan directly

**Why:** one backend runs on many platforms, has good validation, and needs no `unsafe`. The part worth learning here is 2D algorithms, not swapchain management.

**Cost:** no access to platform-specific features such as Metal's programmable blending; the API changes between major versions.

**Revisit when:** `wgpu` is measured to be a bottleneck, or as a separate branch for learning a low-level API.

**Versions:** as of 2026-12-25 the latest release on crates.io is `wgpu` 31.0.1. `winit` 0.31 is still in beta, so the viewer uses the stable 0.30 branch. Both use `raw-window-handle` 0.6; check this again when upgrading either one.

## D2. Have a CPU renderer that runs the same `Picture`

**Why:** GPU bugs often show up only as a black screen or a slight offset. With a reference to compare against, it is clear right away where things go wrong. Its rasterizer is also reused for glyph and path masks.

**Cost:** every feature has to be implemented twice. The CPU renderer favors clarity and does not need to be fast.

**Note:** where both sides share code, they can be wrong in the same way. An independent source is therefore still needed, see [testing](testing.md).

## D3. Start paths with CPU masks, leave compute for later

**Considered:**

| Approach | Why not now |
|---|---|
| Tessellation + MSAA | Few AA levels, memory-hungry targets, and a correct tessellator is very hard to write |
| Stencil-then-cover | Adds passes and stencil state, still needs MSAA |
| Compute from the start | Hard to debug without a reference |

**Why CPU masks:** the AA is exact, glyphs need them anyway, and they become the reference for checking the compute version.

**Cost:** large paths that change every frame will be slow because of rasterization and upload.

**Since M3:** the rasterizer computes exact areas instead of sampling, see [architecture](architecture.md#paths). Its cost per row grows with the number of edges in it.

**Revisit when:** M9 is reached, with measurements from real pages.

## D4. Blend in sRGB space

**Why:** by default, CSS composites colors using their encoded sRGB values. Linear blending is more physically correct, but pages would look different from other browsers.

**Consequence:** targets use `Rgba8Unorm` or `Bgra8Unorm`. With a `UnormSrgb` format the hardware converts to linear when blending.

**Revisit when:** wide gamut or the SVG filter property `color-interpolation-filters: linearRGB` is needed. In that case, convert inside the filter and keep the default.

## D5. Premultiplied colors throughout the pipeline

**Why:** `SrcOver` becomes just `src + dst * (1 - src.a)`, and texture filtering produces no dark fringes. The public API still takes non-premultiplied colors because they are easier to use.

## D6. Build text on `harfrust`, write the rasterization

**Why:** OpenType shaping is a project of its own, and getting it wrong breaks Vietnamese, Arabic and Hindi. `harfrust` does the shaping. Its `Font` type also reads outlines, metrics and bitmaps, so a separate font reader such as `skrifa` is not needed. Rasterization, caching and the atlas are written here.

**Considered:** `cosmic-text` is more convenient, but it also covers layout and fallback, duplicating the browser's work.

**Exception to "no image decoding":** emoji fonts contain PNGs that a host cannot get at, so `pwart_text` decodes those with the `png` crate, with size limits.

## D7. Grayscale AA, no LCD subpixel rendering

**Why:** LCD rendering needs separate coverage for each color channel and a backdrop known to be opaque, which complicates both blending and layers. macOS has also dropped it as the default.

**Cost:** text is less sharp on low-density displays.

## D8. Canvas accepts affine transforms only

**Why:** perspective complicates AA, bounds, flattening and caching. CSS 3D transforms usually apply to a whole element, so the element can be drawn to a flat layer and composited with a 4×4 matrix.

**Cost:** content magnified by perspective may look blurry.

**Revisit when:** the browser needs CSS 3D.

## D9. Data in tables, instances hold only indices

**Why:** changing the color, transform or clip does not break a batch.

**Cost:** requires storage buffers readable from shaders, so it does not run on WebGL2 or on old mobile GPUs. The web is supported through WebGPU instead. Where no suitable GPU exists, a host can fall back to the CPU renderer, which is slow but needs no GPU.

**Revisit when:** a platform that matters lacks storage buffers. The tables could then move into textures without changing the API.

## D10. Write our own geometry types instead of using `kurbo` or `glam`

**Why:** this has to be understood to write flattening and stroking, and the amount of code is small. `kurbo` may appear in `dev-dependencies` for cross-checking.

**Revisit when:** the time spent fixing geometry bugs outweighs what is learned.

## D11. One shader for every shape and paint

**Why:** solid colors, gradients and images on rects, rrects and borders can all share a draw call, which matters more for typical pages than the cost of a few branches. It also keeps the number of pipelines fixed.

**Cost:** every pixel runs through branches it does not need, and a longer shader is harder to optimize for the compiler.

**Revisit when:** M8 measures fill rate as the bottleneck. The most likely split is a fast path for opaque, solid, unclipped rects.

## D12. Nested clips form a chain in the shader

**Considered:** supporting one rrect clip and rasterizing deeper nesting into a mask. That needs the mask atlas from M3, uploads whenever anything moves, and breaks batches when atlas pages change.

**Why the chain:** it handles any depth exactly, with no texture and no extra pass.

**Cost:** the cost per pixel grows with the depth, for every pixel under the clips. Pages rarely nest more than two or three rounded clips.

**Revisit when:** M8 finds real pages with long chains.

## D13. Filter images in the shader instead of with a sampler

**Why:** tile modes can differ per axis and apply to any part of an image, without neighbors bleeding in. A sampler cannot do that for a part of a texture. Hardware also interpolates with low precision that differs between GPUs, while this matches the CPU renderer to within one unit.

**Cost:** four texture reads per pixel instead of one, and no mipmaps for free.

**Revisit when:** mipmaps are added in M8, or image-heavy pages are slow. A sampler could then handle the common case: a whole image with `Clamp`.

## D14. Hosts find system fonts with `fontique`

**Why:** it uses the font services of each platform, including their fallback lists, so it knows which font has Thai or emoji. `fontdb` only scans font files and leaves fallback to the caller.

**Where:** only in the viewer, as an example (`system_text.rs`). `pwart` itself takes font bytes and never looks for fonts, because the web has no access to them.

## D15. Renderers get glyphs through a trait

**Considered:** letting `Font` hold the bytes of the file, with each renderer parsing it through `pwart_text`. Every renderer would then need the font library and a cache of parsed fonts.

**Why the trait:** two functions are all that a renderer needs. `pwart_core` stays free of font code, and tests, icon sets or other font libraries can provide glyphs too.

**Cost:** a virtual call and a locked lookup per glyph.

**Revisit when:** M8 shows that this lookup matters on pages full of text.

## D16. Copy the backdrop instead of using framebuffer fetch

**Considered:** Metal and many mobile GPUs can read the current pixel in the shader, with no copy at all. WebGPU does not offer it. Drawing everything that needs blending into layers would avoid copies of the target, but needs even more memory and passes.

**Why copies:** they work everywhere, and only for the area that is needed. Typical pages use these modes rarely.

**Cost:** a new render pass per copy, which is expensive on GPUs that render in tiles.

**Revisit when:** M8 measures it on mobile, or `wgpu` gains framebuffer fetch.

## D17. Layers have 8 bits per channel

**Why:** the same format as the target, half the memory of 16-bit formats, and the same rounding as other browsers.

**Cost:** soft edges inside a layer are rounded before blending. Modes that divide by small values, such as `ColorBurn`, `ColorDodge` and `Saturation`, magnify this to a few units.

**Revisit when:** wide gamut or HDR is added in M10.

## D18. Strokes are unions of pieces, not outlines

**Considered:** offsetting the path to both sides and connecting the ends, as Skia and most others do. It produces fewer edges, but needs special cases for tight curves, cusps and joins on the inner side, and mistakes show up as spikes and holes.

**Why pieces:** each one is simple and obviously right, and the rasterizer computes exact unions anyway.

**Cost:** about three times as many edges to rasterize. The result is cached like any mask.

**Revisit when:** strokes that change every frame show up in measurements, or when M9 moves paths to the GPU, where overlaps cost more.

## D19. Compute box shadows, blur only what has no formula

**Considered:** a texture per shadow, as with any other blur, or nine patches cut from a cached one, as Skia does. Both need textures, passes and a cache. Nine patches also fail when the blur is larger than the box, or the corners are uneven.

**Why a formula:** no texture, no pass and no cache, for any size and transform. The result is within 1% of a real blur of the real shape; CSS allows 5%.

**Cost:** up to 32 evaluations of the error function per pixel for rounded boxes.

**Revisit when:** M8 finds pages where large shadows dominate the time for shading.

## D20. Large blurs work on a smaller copy

**Considered:** blurring at full size, which needs over 1500 samples per pixel for the largest sigma. Three box blurs, which the specification allows, are independent of the size only with running sums, and those need compute shaders. Dual Kawase blurs are fast but not Gaussian, and only offer some sizes.

**Why:** at most 49 samples per pixel and axis, with a result that differs from the exact blur by at most 2 of 255 in all scenes. The CPU renderer always does the exact blur, so this stays checked.

**Cost:** linear interpolation is not exactly a Gaussian. It is good enough because the small image keeps a sigma of at least about 4.

**Revisit when:** M8 measures blurs on mobile.

## D21. Backdrop filters are a command, not a property of layers

**Considered:** a `backdrop` field in `LayerPaint`, like Skia. The filtered backdrop would then become the content of the layer, and the opacity of the layer would also apply to it.

**Why a command:** it does one thing, which is easy to describe: replace what is inside of a shape. The shape gives the round corners and the edge for the mirror, which layers do not have. Glass, tint and content are then drawn on top like anything else.

**Cost:** opacity on an element with a `backdrop-filter` has to be combined by the caller.

**Revisit when:** the browser needs that combination.
