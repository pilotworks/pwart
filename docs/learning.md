# Learning

Read just enough for the current milestone, then write code. There is no need to read everything before starting.

## By milestone

| Milestone | Understand | Read |
|---|---|---|
| M0 | Buffers, pipelines, bind groups, render passes | [Learn Wgpu](https://sotrh.github.io/learn-wgpu/) |
| M1 | Affine matrices, instancing, painter's algorithm | [WebGPU Fundamentals](https://webgpufundamentals.org/) |
| M2 | Signed distance functions, screen-space derivatives | [2D distance functions](https://iquilezles.org/articles/distfunctions2d/), [CSS Backgrounds](https://www.w3.org/TR/css-backgrounds-3/) |
| M3 | Béziers, winding numbers, coverage | [A Primer on Bézier Curves](https://pomax.github.io/bezierinfo/), [Flattening quadratic Béziers](https://raphlinus.github.io/graphics/curves/2019/12/23/flatten-quadbez.html) |
| M4 | Glyphs, baselines, shaping | [Text Rendering Hates You](https://faultlore.com/blah/text-hates-you/), [HarfBuzz manual](https://harfbuzz.github.io/) |
| M5 | Porter-Duff, isolated groups | [Compositing and Blending](https://www.w3.org/TR/compositing-1/) |
| M6 | Offset curves, joins, caps | [Parallel curves of cubic Béziers](https://raphlinus.github.io/curves/2022/09/09/parallel-beziers.html) |
| M7 | Gaussians, separable kernels | [Fast Rounded Rectangle Shadows](https://madebyevan.com/shaders/fast-rounded-rectangle-shadows/) |
| M8 | Tiles, invalidation | [WebRender source](https://github.com/servo/webrender) |
| M9 | Compute, prefix sums | [Vello source](https://github.com/linebender/vello) |

## Throughout

- [Web Browser Engineering](https://browser.engineering/): the full picture from HTML to pixels.
- [Skia documentation](https://skia.org/docs/): for comparing API semantics.

## Whose code to read

| Project | What it teaches |
|---|---|
| `tiny-skia` | Fills and strokes on the CPU, much more compact than Skia |
| WebRender | Batching, clips and tile caching for web pages |
| Vello | Paths on the GPU using compute |
| Skia | Edge cases. Find the exact function you need, do not read from the start |

Try it yourself before looking at a solution: code read after getting stuck is remembered longer. When copying or porting code from another project, check the license and credit the source.

## Self-check questions

If you can answer these without looking them up, move on to the next milestone:

- **M1:** When may two draw commands be reordered? Why is overlap within one batch still correct?
- **M2:** Why does an rrect SDF give the wrong edge softness under non-uniform scale?
- **M3:** For which shapes do `NonZero` and `EvenOdd` differ? Why flatten after transforming?
- **M4:** Why are several copies of a glyph needed for different subpixel positions?
- **M5:** Why does group opacity differ from opacity on each element?
- **M6:** Why must stroking happen before the transform, while flattening happens after?
- **M7:** Why can a two-dimensional blur be split into two one-dimensional passes?
