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

**Revisit when:** M9 is reached, with measurements from real pages.

## D4. Blend in sRGB space

**Why:** by default, CSS composites colors using their encoded sRGB values. Linear blending is more physically correct, but pages would look different from other browsers.

**Consequence:** targets use `Rgba8Unorm` or `Bgra8Unorm`. With a `UnormSrgb` format the hardware converts to linear when blending.

**Revisit when:** wide gamut or the SVG filter property `color-interpolation-filters: linearRGB` is needed. In that case, convert inside the filter and keep the default.

## D5. Premultiplied colors throughout the pipeline

**Why:** `SrcOver` becomes just `src + dst * (1 - src.a)`, and texture filtering produces no dark fringes. The public API still takes non-premultiplied colors because they are easier to use.

## D6. Build text on `harfrust` and `skrifa`, write the rasterization

**Why:** OpenType shaping is a project of its own, and getting it wrong breaks Vietnamese, Arabic and Hindi. `harfrust` handles shaping, `skrifa` reads fonts and outlines. Rasterization, caching and the atlas are written by hand.

**Considered:** `cosmic-text` is more convenient, but it also covers layout and fallback, duplicating the browser's work.

**Open:** the library for finding system fonts. To be decided in M4.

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
