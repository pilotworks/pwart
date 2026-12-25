# Performance

What was measured, what it led to, and what is still slow. Numbers without a date and a machine are worth nothing, so every table names both.

## Measuring

```bash
cargo run --release -p pwart_bench -- metal            # everything, about 30 seconds; or wgpu
cargo run --release -p pwart_bench -- metal "long page" # only names that contain this
cargo run --release -p pwart_viewer -- --scroll-test 8 # scrolls in a real window
```

- `Renderer::start_profiling` measures the CPU time of each step. The host passes in a clock, because there is none that works on every platform. The backend tells how long the GPU was busy, if the device can measure that.
- `FrameStats` counts draw calls, passes, new masks and bytes sent to the GPU. These do not vary between runs.
- The benchmark waits for each frame, so the GPU runs at a low clock rate. Real frames in a row are faster.
- **Compare two versions by running them in turns.** Other programs easily double all times, and a comparison with numbers from an hour ago says nothing. A shader change that doubled the cost of text was only found this way.

## Results for M8

Apple M1 Pro (Metal, macOS 27.2), 25 December 2026, 3024 x 1964 pixels at a scale of 2. "Before" is commit `238582f` with only the measurements added, "after" is the commit that adds this file. Milliseconds per frame, median of 60 frames. Of two or three runs in turns, the fastest counts, because other programs were busy.

| Picture | CPU before | CPU after | GPU before | GPU after |
|---|--:|--:|--:|--:|
| Page, 6 rows of cards | 1.16 | 0.72 | 13.00 | 4.15 |
| Page with 1000 cards | 29.96 | 1.46 | 14.88 | 4.29 |
| The same, scrolling | 29.34 | 1.45 | 13.99 | 4.78 |
| **The same, scrolling on tiles** | | **0.05** | | **0.17** |
| The same on tiles, recorded again with a blinking cursor | | 1.77 | | 0.94 |
| The same on tiles, with everything changed | | 2.39 | | 4.66 |
| 10,000 rects | 0.62 | 0.99 | 2.12 | 2.60 |
| Screen full of text | 2.13 | 2.43 | 1.00 | 1.02 |
| Large path that changes every frame | 3.93 | 4.61 | 1.11 | 2.23 |
| 8 rounded clips inside of each other | 0.25 | 0.20 | 10.03 | 3.99 |
| 32 rounded clips inside of each other | 0.27 | 0.23 | 35.91 | 12.24 |
| Clip by a path | 0.18 | 0.12 | 1.36 | 1.35 |
| Blur of the whole screen, sigma 4 px | 0.35 | 0.32 | 25.85 | 25.08 |
| Blur of the whole screen, sigma 8 px | 0.34 | 0.35 | 49.63 | 10.91 |
| Blur of the whole screen, sigma 32 px | 0.39 | 0.34 | 6.52 | 5.71 |
| Blur of the whole screen, sigma 256 px | 0.38 | 0.34 | 10.22 | 5.62 |
| 20 layers as large as the screen | 0.83 | 0.94 | 20.33 | 20.38 |
| 50 overlapping rects with `Multiply` | 2.50 | 2.15 | 11.37 | 11.10 |

A few rows got slower on the CPU: 10,000 visible rects now each get their bounds computed one more time.

**Scrolling in a window** of 3024 x 1800 pixels at 120 Hz, the page with 1000 cards, 40 pixels per frame, three runs of 6 seconds: 119.2, 119.5 and 120.0 frames per second. 3, 4 and 0 of about 670 frames were late. The CPU took 0.26 ms for most frames and at most 5 ms, so the late ones may be due to other programs; this was not examined.

**Strokes and hostile paths.** The most expensive glyph with a stroke wider than itself went from 96 to 10 ms, and the most expensive curve without dashes in 100 random pictures from 31 to 7.5 ms. The masks did not change by a single bit.

## Metal compared with `wgpu`

Same machine, 25 December 2026. "M8" is commit `ee0e7ab`, where the renderer still called `wgpu` directly. The others are the commit that adds this section. Three runs of each in turns, of which the fastest counts. Other programs kept the machine very busy, so only compare numbers within a row. Milliseconds per frame.

| Picture | Upload and encode: M8 | `wgpu` | Metal | GPU: M8 | `wgpu` | Metal |
|---|--:|--:|--:|--:|--:|--:|
| Long page, scrolling without tiles | 0.40 | 0.41 | 0.10 | 6.23 | 5.81 | 5.75 |
| Long page on tiles, everything changed | 0.52 | 0.51 | 0.10 | 7.79 | 7.31 | 7.18 |
| 10,000 rects | 0.48 | 0.51 | 0.10 | 3.39 | 3.09 | 3.29 |
| Screen full of text | 0.40 | 0.40 | 0.09 | 2.71 | 2.51 | 2.52 |
| Blur of the whole screen, sigma 8 px | 0.39 | 0.46 | 0.12 | 10.98 | 10.92 | 11.30 |
| 20 layers as large as the screen | 1.03 | 1.10 | 0.24 | 19.91 | 19.88 | 19.37 |
| 50 overlapping rects with `Multiply` | 2.74 | 2.44 | 0.94 | 11.15 | 10.55 | 10.92 |

The layer of our own costs nothing that can be measured. Handing work to Metal directly takes a quarter to a third of the CPU time, because `wgpu` checks every call and tracks the state of every resource. The GPU does the same work either way.

## What made the difference

1. **Skip before computing.** Planning looked at every glyph of a page to find out that it is not visible. Now the bounds of a whole run are enough, and they are remembered.
2. **Shaders pay for what they could do.** Shadows computed all 16 strips even below the box that hides them. A loop over four corners with an array was slow, but writing the same formula out four times made *every* pixel slower, including those of text: the GPU runs fewer pixels at once when a shader needs more registers. Now there is one place that computes a corner.
3. **Clips that cover a shape completely are left out** of its chain, so only shapes near an edge pay for them.
4. **Smaller blurs on a smaller copy.** The limit was at 8 pixels went to 4 in M8, and to 3.5 with a better filter for shrinking. Below, some results would differ from the exact blur by more than 2 of 255.
5. **Edges that cancel out.** Neighboring pieces of a stroke share an edge, once in each direction. Leaving out both changes nothing, and the time per row grows with the square of the number of edges.

## Paths: CPU and compute shaders

Apple M1 Pro (Metal), 25 December 2026, 3024 x 1964 pixels, `pwart_bench -- metal chang cpu` and `... gpu` in turns, the commit that adds this section. Milliseconds per frame, the fastest of three medians, while other programs were busy. The GPU times include drawing the picture. All paths change in every frame, so no mask can be used again.

| Picture | CPU time: masks by CPU | by compute | GPU time: masks by CPU | by compute |
|---|--:|--:|--:|--:|
| Path of 100 px | 0.26 | 0.05 | 1.82 | 1.65 |
| Path of 250 px | 0.42 | 0.04 | 1.84 | 1.45 |
| Path of 500 px | 1.09 | 0.07 | 1.47 | 1.46 |
| Path of 1000 px | 3.08 | 0.13 | 2.19 | 2.04 |
| Path of 1800 px | 10.04 | 0.21 | 2.99 | 3.93 |
| Stroke of 800 px | 2.66 | 0.17 | 2.03 | 2.82 |
| 50 paths of 300 px | 26.82 | 0.98 | 3.75 | 11.47 |
| Map with 20,000 edges | 147.88 | 1.91 | 3.91 | 15.41 |

## Smaller blurs and photos

Same machine and day, whole screen, GPU time in ms. The column for M8 is from the table at the top, on `wgpu`.

| Sigma | M8 | Now |
|---|--:|--:|
| 3 px | | 6.49 |
| 4 px | 25.08 | 7.02 |
| 8 px | 10.91 | 5.87 |
| 32 px | 5.71 | 5.56 |
| 256 px | 5.62 | 5.84 |

Most of the difference for small blurs is a single check: every sample asked whether it was outside of the image. Pixels that are far enough from the edges now skip that, which alone made a sigma of 3 px three times faster.

Shrinking a photo of 12 million pixels went from 30, 17 and 10 ms to 22, 9 and 5 ms, for a half, a quarter and an eighth of the size.

A key press in a note of 20,000 characters takes 3.7 ms in `pwart_notes`, for the layout, both scroll areas and the glass (`--typing-test`).

## Programs and layers in space

Apple M1 Pro (Metal), 25 December 2026, 3000 x 2000 pixels, the commit that adds this section, while other programs were busy. GPU time to cover everything once, the best of three.

| Paint | ms | ns per pixel |
|---|--:|--:|
| Solid color | 0.51 | 0.08 |
| Program with 3 instructions | 7.58 | 1.26 |
| Program with 12 instructions | 9.55 | 1.59 |
| Program with 22 instructions | 13.13 | 2.19 |
| Program with 57 instructions | 29.76 | 4.96 |
| Layer in space, with a solid color in it | 1.21 | 0.20 |

A program costs about as much as 15 solid colors before its first instruction, and one more for each. A whole screen is possible, but only for a few of them.

Creating a renderer takes 6 ms, with twice as many pipelines as before.

Everything else is about as fast as before M10. All pictures of `pwart_bench` were compared with the version before it, and those that differed ten more times in turns. The fastest times then were within 2%, except for `tiles: long page, all new` with 9.1 instead of 8.1 ms. The machine was too busy to tell whether that one is real.

## In a browser

Chromium on an Apple M1 Pro, 25 December 2026, 1958 x 1470 pixels, the commit that adds this section. Scrolling through the long page by 40 pixels per frame, 200 frames, three times: 0.27 to 0.44 ms per frame for the CPU and the GPU together, without showing anything. The program has 3.1 MB, or 1.0 MB with gzip. That includes the scenes and their fonts.

How smooth it looks has not been measured: the browser window was hidden, and hidden windows get only one frame per second.

## Layout of a page

Apple M1 Pro, 25 December 2026, release build, the commit that adds this section. Styles, boxes, layout and recording of `pwart_page` after a change of the window size, the median of 20 sizes: 0.34 ms for the example page, and 10.6 ms for one that is 50 times as long. The first time takes about 60 ms for each, mostly for finding and reading fonts.

## Still slow

- 32 clips inside of each other. A mask would be faster, but no real page with that many is known, see [D12](decisions.md#d12-nested-clips-form-a-chain-in-the-shader).
- Many large paths that change in every frame keep the GPU busy: 11 ms more for the map above. Pixels where edges meet take 64 samples each.
- Layers as large as the screen cost about 1 ms each.
- After a change, all commands are compared again, not just those that are visible: 1.8 ms for the page above.
- Nothing has been measured on another GPU, on the web or on a phone.
