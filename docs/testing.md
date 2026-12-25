# Testing

All of the layers below exist. For benchmarks, see [performance](performance.md).

## Test layers

| Layer | Catches | Needs a GPU |
|---|---|---|
| Unit tests | Geometry, flattening, batching, atlas packing | No |
| CPU vs GPU comparison, on every backend | Shader bugs, draw order, coordinates | Yes |
| Reference image comparison | Unintended changes over time | Depends |
| Comparison with an independent source | Misread semantics, CPU and GPU both wrong | No |
| Randomized tests, fuzzing | Panics, infinite loops, broken invariants | No |
| Benchmarks | Slowdowns | Yes |

## Scenes

Each scene is a Rust function that records into a `Canvas`, shared by tests, the viewer and benchmarks. They live in `crates/pwart_testing/src/scenes.rs`. Fonts for them are bundled through crates (`crates/pwart_testing/src/fonts.rs`), so results do not depend on what is installed. Name scenes after what they check: `rrect_nonuniform_scale`, not `test_12`.

A new drawing feature needs at least: the basic case, a half-pixel offset, rotation with non-uniform scale, being clipped, and alpha.

## Comparing images

Different GPUs give results that differ by a few units, so do not compare for exact equality:

- Compare each channel of the premultiplied color. The color of a transparent pixel has no meaning.
- The tolerance has two parts: the maximum difference per channel, and the number of pixels allowed to exceed it. Using only an average would miss a single wrong line.
- The default tolerance between CPU and GPU is 2 per channel with no exceptions, based on the measurements below. A scene that needs more declares it individually, with a reason.
- On failure, three images are saved in `target/image-failures`: expected, actual, and the amplified difference.

On the same GPU and backend, two ways of rendering the same `Picture` (with or without batching, with or without a cache) must match **exactly**.

## Measured accuracy

Measured for M8 on an Apple Silicon Mac (Metal, macOS 27.2) with `cargo test --workspace -- --nocapture`. CI also runs everything on lavapipe (Linux, Vulkan) and WARP (Windows, Direct3D 12), see "GPUs that round early" below. Real GPUs of other makers have not been measured.

| Comparison | Result |
|---|---|
| CPU vs GPU, 66 scenes at 1x and 1.5x | at most 1 per channel; 2 for blend modes and large blurs, 4 in `blend_groups` and `filter_colors`, see below |
| CPU vs GPU, 100 random pictures, and once 1000 | at most 4 per channel; 45 pixels of 30 million were off by more than 2 |
| Box shadows vs a blur at four times the resolution, 4 shapes and 3 sizes | at most 0.0101; CSS allows 0.05 |
| Blurs vs the two-dimensional definition, 3 sizes | less than 0.008 |
| Metal vs `wgpu` on the same GPU, 57 scenes and 100 random pictures | 128 identical, 28 differ by 1, one by 2 in a single pixel |
| Paths from compute shaders vs the CPU, 120 random paths, a third of them strokes | at most 2 per channel |
| Blurs vs the CPU, 14 sizes, thin lines | at most 2 per channel |
| CPU vs GPU on wide targets, 66 scenes | at most 1.4 steps of 1/255, except for 40 pixels per scene |
| Every instruction of programs vs the CPU, 35 expressions | at most 2 per channel, except for up to 40 of 4096 pixels where a value jumps |
| Combined paths vs their definition, 150 pairs with all operations, and 120 with results of others | right at every point that is at least 0.1 away from an edge |
| Pictures inside of pictures vs their commands, all scenes | identical |
| With vs without batching, 100 random pictures | identical |
| On tiles vs directly, all scenes | identical |
| Tiles after random changes and scrolling vs new tiles, 144 frames, and once 720 | identical |
| With little memory for layers vs plenty, 80 random pictures | identical |
| CPU vs exact area, axis-aligned rects | rounding only |
| CPU vs exact area, 3000 rotated rects | at most 0.08 per pixel; no bias (0.002 pixels on average) |
| CPU vs 32x32 supersampling, rounded corners under 6 transforms | at most 0.1 per pixel; at most 0.01 on average |
| CPU vs 24x24 supersampling, 60 random paths | at most 0.032 per pixel, part of it from the sampling itself; at most 0.0004 on average |
| Hostile input (NaN, infinities, huge values), 2000 pictures, and once 108,000 | no panics |
| Hostile strokes and paths, once 2742 on their own | no panics; the slowest took 2.4 s, all but two less than 0.3 s |
| Damaged fonts, 300, and once 60,000 | no panics |
| Scrolling a page of text in 49 steps | no glyph rasterized again |
| 24 blend modes vs `tiny-skia`, 4 vs the specification, 300 to 500 colors each | at most 2 per channel |
| Round strokes vs their definition, 9 paths and 40 random curves | at most 0.05 per pixel, most of it from the 12x12 samples; no bias |
| 200 random polylines vs `tiny-skia` | at most 53 of 255 in single pixels, because it samples coarsely; at most 0.16 of 255 on average |

CPU and GPU share the rasterizer for small path masks, so comparing them does not check those. The supersampling tests do. Masks of 128 x 128 pixels and more are computed by a shader, which is independent.

The CPU and the GPU round to 8 bits after every blend, not always in the same direction, so stacks of translucent shapes can drift apart by more than 1. Some blend modes divide by small values and magnify such differences. `blend_groups` therefore has a tolerance of 6, and random pictures leave these modes out. `Overlay` and similar ones only double a difference, and stay in: random pictures have a tolerance of 4. In `filter_colors`, `saturate(2.5)` multiplies a difference of 1 by 3.4.

**GPUs that round early.** Most GPUs compute a blend precisely and then round the result to 8 bits. The software renderers of Linux (lavapipe) and Windows (WARP) round the color once more before. WebGPU allows both, and every blend can then be off by one more. The tests find out which kind they run on, and only allow the second one a difference of 3, and 12 in `blend_groups`. That this is all there is to it was checked twice: with the same rounding in the CPU renderer, 36 wrong pixels in `box_shadow` became none. And on targets with 16-bit floats, all scenes are as close to the CPU as on an Apple GPU, at most 1.4 steps of 1/255.

Where a color jumps, such as hard gradient stops or nearest sampling, rounding decides which side a pixel falls on. Two renderers may then disagree completely about that pixel. Random pictures avoid such jumps, and scenes place them away from pixel centers.

## Reference images

- They are in `crates/pwart_testing/references`, one for each scene, and are generated by the CPU renderer so they do not depend on the machine. The tolerance is 1 per channel, for platforms that round differently. That has not been tried yet.
- `cargo run -p pwart_raster --example update_references` replaces those that changed, and names them.
- They are updated by a separate command, never automatically. The commit that updates them must say why the image changed, and whoever makes it must open the image and look.

## Independent sources

- Supersampling written inside the tests, for rounded corners and path fills. More precise than comparing with another rasterizer, which would have its own errors.
- The definition of a round stroke: everything within half the width of the line. Checked by measuring distances, for curves with cusps, loops and turns tighter than the pen, and under transforms.
- Gaussian blurs computed from the definition: in two dimensions at once and up to five standard deviations. For box shadows, on a grid four times as fine, because with a sigma of one pixel a normal grid is itself off by more than 1%.
- `tiny-skia` (dev-dependency) for blend modes, and for polylines with all joins, caps and dashes. Its version 0.12 has a mistake in `Hue`, `Saturation`, `Color` and `Luminosity`: it does not cut off negative values. Those are checked against a literal transcription of the specification instead.
- Screenshots from a real browser for CSS features. For visual inspection only.

## Properties worth testing with random input

- Computed bounds always contain every pixel drawn.
- Batching does not change the result.
- Neither do tiles, whatever changed before, or the memory limit. A mistake in finding changes shows up as stale pixels that no fixed scene would catch.
- The total coverage of a convex polygon fully inside the image is approximately its area.
- Reversing a contour's direction does not change the fill.
- Translating a path by whole pixels translates the mask by exactly the same amount.
- Every flattened point is within tolerance of the original curve.

## Fuzzing

```bash
cargo run -p pwart_fuzz                     # every target for a minute
cargo run -p pwart_fuzz -- canvas 600       # one target for ten minutes
```

`pwart_fuzz` keeps input that reaches new code and changes it a little at a time. It reports panics, input that takes too long or never ends, and input that takes a gigabyte of memory. Why it is our own is in [D27](decisions.md#d27-a-fuzzer-of-our-own).

| Target | Tries |
|---|---|
| `path` | Filling, stroking and tiling a path |
| `path_ops` | Combining paths, and then the results |
| `program` | Source code of programs, and running what compiles |
| `canvas` | All commands with the GPU renderer, whose own commands are checked |
| `reference` | All commands with the CPU renderer |
| `font` | Damaged fonts: outlines, colors, axes, bitmaps, shaping |

Failures are saved in `crates/pwart_fuzz/failures`, where a test runs them again. Such a file only means something until a target reads its input differently, so **write a real test for every failure** as well.

Found so far, and fixed: a loop without end for strokes on tiny text; blurs and backdrop filters that needed textures larger than possible.

## Backends

The tests of the renderer are in `crates/pwart_gpu/tests/suite`, without naming a graphics API. `tests/wgpu.rs` and `tests/metal.rs` include them, and so should every new backend. On macOS, check the use of Metal itself with:

```bash
MTL_DEBUG_LAYER=1 cargo test -p pwart_gpu --test metal
```

## In a browser

```bash
cargo install wasm-bindgen-cli --version 0.2.131 --locked --root target/tools   # once
./crates/pwart_web/build.sh
python3 -m http.server 8321 --bind 127.0.0.1 --directory target/web
```

Then open <http://localhost:8321> and press "Compare all with the CPU". Both renderers run in the browser. The version of the tool has to be that of `wasm-bindgen` in `Cargo.lock`.

Result on 25 December 2026, in Chromium on an Apple M1 Pro: all 66 scenes at 1x and 1.5x are within the same tolerances as on the desktop, and WebGPU had nothing to complain about. This does not run in CI.

## Debugging the GPU

1. Read the `wgpu` validation errors first. Set a `label` on every buffer, texture, pipeline and pass.
2. Capture a frame with the Metal Debugger in Xcode to inspect each draw call.
3. Make the shader output intermediate values directly as colors: SDF distance, UVs, coverage.
4. The viewer should have modes for showing batch bounds, overdraw and atlas contents.

## Benchmarks

`pwart_bench` measures the CPU and the GPU separately. How to use it, and how to compare two versions, is described in [performance](performance.md). Always use release builds and record the machine, GPU, resolution and commit.
