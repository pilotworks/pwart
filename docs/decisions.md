# Design decisions

Each entry records the choice, the reasoning, the cost and when to revisit it. When a decision changes, edit the existing entry and add the date; do not delete the original reasoning.

## D1. Draw through backends of our own, `wgpu` being one of them

**Before:** until M8, the renderer called `wgpu` directly. That runs on many platforms, but the abstraction was that of `wgpu`: pwart could not be used without it, and no other graphics API could be added.

**Why a layer of our own:** a general-purpose library should fit into hosts that already use Metal, Vulkan or Direct3D, and work without a large dependency. Skia is built the same way.

**Why keep `wgpu`:** it is the only way into browsers, and covers Windows, Linux and Android until they have backends of their own. In Skia, Dawn has this role.

**Why Metal as well:** a layer with one implementation only fits that one. Metal showed what was missing, such as the rule that a write replaces the whole buffer. It also needs less CPU time, see [performance](performance.md#metal-compared-with-wgpu).

**Why generics instead of trait objects:** no cost for calls, and each backend keeps its own types, so nothing has to be cast. The price is that `Renderer` has a type parameter, and that a program with two backends contains the renderer twice.

**Cost:** backends that call an API directly need `unsafe`, and every feature of the renderer has to work in all of them. The tests run on every backend.

**Revisit when:** something needs a feature that not all APIs have, such as reading the target in Metal (see [D16](#d16-copy-the-backdrop-instead-of-using-framebuffer-fetch)). Then `Capabilities` has to say so.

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

**Cost:** a layer has the same resolution everywhere, namely that of its nearest part. Parts that are far away have too many pixels and can flicker.

**Done in M10** with `save_layer_3d`. Nothing else had to learn about perspective.

**Revisit when:** strongly tilted layers matter. Smaller copies of the layer would help.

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

**Measured in M8:** each rounded clip takes about 0.35 ms for a screen of 6 million pixels. A mask takes less than a single one of them, however many clips it stands for. Shapes that lie completely inside of a clip now skip it, so few pixels on real pages pay at all.

**Revisit when:** a real page with long chains turns up.

## D13. Filter images in the shader instead of with a sampler

**Why:** tile modes can differ per axis and apply to any part of an image, without neighbors bleeding in. A sampler cannot do that for a part of a texture. Hardware also interpolates with low precision that differs between GPUs, while this matches the CPU renderer to within one unit.

**Cost:** four texture reads per pixel instead of one, and no mipmaps for free, see [D23](#d23-shrink-images-on-the-cpu-instead-of-using-mipmaps).

**Revisit when:** image-heavy pages are slow. A sampler could then handle the common case: a whole image with `Clamp`.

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

**With wide color,** layers have the format of the target, which is `Rgba16Float`. See [D31](#d31-extended-srgb-for-wide-color-and-hdr).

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

**Why:** at most 25 samples per pixel and axis, with a result that differs from the exact blur by at most 2 of 255 in all scenes. The CPU renderer always does the exact blur, so this stays checked.

**Cost:** shrinking and enlarging are not exactly Gaussian. Linear interpolation blurs most in the middle between two pixels and not at all on top of one, so M8 replaced it by a quadratic B-spline, which blurs equally everywhere. Shrinking had the same problem, so the last halving now uses the weights 1, 3, 3, 1 instead of an average. The small image can then have a sigma as low as 1.6 instead of 4.

**Revisit when:** M8 measures blurs on mobile.

## D21. Backdrop filters are a command, not a property of layers

**Considered:** a `backdrop` field in `LayerPaint`, like Skia. The filtered backdrop would then become the content of the layer, and the opacity of the layer would also apply to it.

**Why a command:** it does one thing, which is easy to describe: replace what is inside of a shape. The shape gives the round corners and the edge for the mirror, which layers do not have. Glass, tint and content are then drawn on top like anything else.

**Cost:** opacity on an element with a `backdrop-filter` has to be combined by the caller.

**Revisit when:** the browser needs that combination.

## D22. Find changes by comparing commands

**Considered:** letting the host say what changed. That is what most toolkits do, and a constant source of bugs: whoever forgets something leaves stale pixels behind. Also hashes per tile, as in WebRender, which are compact but can collide.

**Why comparing:** pictures are immutable and the cache keeps the last one, so both can simply be compared. For every tile, the commands that touch it are compared from both ends, and what remains in the middle is drawn again. Glyph runs, images and paths are shared between recordings, which makes this fast: 1.8 ms for a page with 1000 cards, including planning the redraw.

**Cost:** the whole new picture is looked at after every change. Two changes on the same tile also redraw what is between them.

**Consequence:** drawing a part of a picture must give exactly the same pixels as drawing all of it. Anything whose rounding depends on where the drawn area begins breaks that. Blurs therefore average blocks at fixed positions, and large paths are rasterized in fixed cells.

**Revisit when:** recording and comparing long pages takes too long. Pictures inside of pictures would let unchanged parts be skipped as a whole.

## D23. Shrink images on the CPU instead of using mipmaps

**Considered:** mipmaps on the GPU, the usual way. They cover a whole texture, so parts of a sprite sheet bleed into each other at higher levels, and tiles of odd sizes no longer fit. They need a third more memory on top of the full image.

**Why:** a copy of just the part that is drawn, just as large as needed, has none of these problems. A photo of 48 MB shown as a thumbnail sends less than 1 MB to the GPU. Both renderers share the code. The remaining reduction is less than a half, which linear filtering can do.

**Cost:** the first frame with a large photo waits for the CPU. For 12 million pixels, that is 5 ms if the copy has an eighth of the size, 9 ms for a quarter and 22 ms for half. `prepare_images` does it in advance, on a thread of the host. Copies are made again when an animated size passes a power of two.

**Revisit when:** hosts forget to prepare images, and it shows.

## D24. Limit work by counting, not by time

**Considered:** stopping when a frame has taken too many milliseconds.

**Why counting:** the same picture always gives the same result, on a slow machine as well as in a test. Steps of the rasterizer take 4 to 12 nanoseconds each on the development machine, measured with 18,000 hostile paths, so they are a good stand-in for time.

**Cost:** a slow machine waits longer than intended, unless the host lowers the limit. A path of enormous detail that somebody really wants to see is refused, unless the host raises it.

**With compute shaders,** only sorting edges into tiles counts, which is little work. Each edge in a tile counts 32 steps for what it costs the GPU.

**On the GPU,** the planner counts pixels, with factors for clips, filters, backdrops and programs. They were measured on one machine, and only have to tell a slow frame from one that never ends.

## D25. Write shaders in WGSL and translate them

**Considered:** a version of each shader for every API. The shape shader alone has 700 lines, and four copies of it would soon differ. Also a shading language of our own, like SkSL in Skia. That gives full control, but is a project of its own.

**Why WGSL:** it exists already, is close to all the others, and `naga` translates it into the languages of Metal, Vulkan, Direct3D and OpenGL. `wgpu` uses `naga` as well, so both ways lead to nearly the same code.

**When:** at run time, when the renderer is created. This keeps the build simple and costs a dependency on `naga` in every backend.

**Checks are off:** `wgpu` makes every access to a buffer safe, because shaders from web pages are not to be trusted. Ours are part of the library and compute all indices from data that the renderer made, so the Metal backend leaves these checks out. The two backends therefore differ by one step in some pixels.

**Revisit when:** startup is too slow, or `naga` too large for some host. The translation could then happen when pwart is built.

## D26. Sort edges on the CPU, compute coverage on the GPU

**Considered:** doing everything on the GPU, like Vello: flattening, sorting and coverage in about a dozen shaders with several prefix sums. Also triangles with a stencil buffer, or multisampling, which have few steps of coverage.

**Why this split:** of the time that the CPU needs for a mask, nearly all goes into computing coverage row by row. Flattening and sorting take 2 ms even for 20,000 edges. One shader is much easier to understand and debug than twelve, and the sorting can be tested without a GPU.

**Why the result goes into the atlas:** drawing, clipping and caching stay the same, and a path that does not change costs nothing.

**Why not for small paths:** glyphs would each need a copy from the buffer to the atlas. Below about 100 pixels, neither way is clearly faster.

**Cost:** the backend needs compute shaders, or the CPU does all of it as before. The GPU also spends time on it, which matters if the GPU is the bottleneck.

**Revisit when:** flattening becomes the slowest part, for example for maps with millions of edges.

## D27. A fuzzer of our own

**Considered:** `cargo-fuzz`, the usual choice. It needs a nightly compiler and another tool.

**Why our own:** the part that matters is small. LLVM adds a counter to every branch, also with the stable compiler, and calls a function with their addresses. Keeping input that reaches new branches takes about 200 lines. In exchange, everyone can run it with `cargo run`, and it checks time and memory as well.

**A backend that draws nothing** checks every command that the renderer gives to the GPU. This finds mistakes that graphics APIs may ignore, and tries hundreds of pictures per second.

**Cost:** fewer and simpler ways to change input than libFuzzer has.

**Revisit when:** it no longer finds anything, although there is something to find.

## D28. Color glyphs are pictures

**Considered:** images for each size, like bitmap emoji. A command of their own that renderers draw.

**Why pictures:** a `COLR` glyph consists of paths, gradients, transforms and layers, which is what a `Picture` is. `Canvas` copies it while recording, so renderers, tiles and the search for changes did not need a single line. It stays sharp at any size.

**Cost:** about 20 commands per glyph instead of one. Recording 1000 of them took 0.5 ms.

**Revisit when:** a page full of such emoji is slow.

## D29. Combine paths on a grid of whole numbers

**Considered:** computing where curves cross directly, like Skia. That keeps the result exact, but every decision depends on floating point numbers, and two of them can contradict each other. Skia has worked on such cases for years.

**Why a grid:** with lines between whole numbers, the question on which side a point lies has an exact answer. The shape can be off by a tiny amount, but never has a hole. Each line remembers which part of which curve it stands for, so the result consists of curves again. Newton's method then finds the exact crossings.

**What went wrong first:** rounding a crossing to the grid can place it one step beside the end of a line. The tiny line between them met others again, one step farther in every round, without end. Crossings that close to an end now use the end.

**Cost:** slower than a direct method for simple shapes. Curves that touch without crossing can count as crossing if they are closer than 1/2000 of their size.

**Revisit when:** somebody combines paths in every frame.

## D30. Interpret programs instead of compiling them

**Considered:** translating them to WGSL and creating a pipeline for each, like Skia's runtime effects.

**Why not:** creating a pipeline can take longer than a frame, and at least seven would be needed for each program, one for every kind of blending. Either the first frame stutters, or hosts have to announce programs in advance. Skia is known for the former.

**Instead,** programs become a list of instructions in a storage buffer, and pipelines that always exist carry them out. New programs cost nothing, different ones can share a draw call, and no source code from strangers ever reaches a driver. The CPU renderer runs the same instructions, so the reference works for programs as well.

**Cost:** time on the GPU, see [performance](performance.md#programs-and-layers-in-space). There are no loops, but that also means that every program ends.

**Rare paints have pipelines of their own.** Programs, layers in space, gradients between two circles and converted images were in the shader for everything else at first. That made layers 16% slower, even in pictures without any of them.

**Revisit when:** programs are used for more than effects. Popular ones could be compiled in the background, and interpreted until then.

## D31. Extended sRGB for wide color and HDR

**Considered:** linear light, which most HDR systems use. Or the space of the screen.

**Why:** everything stays as it is: blending, gradients and filters work on the same numbers as before, and colors inside of sRGB look the same on every target. Only the limits at 0 and 1 are gone. macOS and iOS can show this directly.

**Cost:** other systems want linear numbers, and need another pass at the end. 16-bit floats take twice the memory. Blend modes that are only defined from 0 to 1 cannot go beyond.

**Images keep their own numbers** and are converted while drawing. Converting them to 8-bit sRGB first would lose the colors that they were made for.

**Revisit when:** Windows or Android get wide color, or when HDR images are needed.

## D32. Memory runs out with an error, not a crash

**Why:** `create_buffer` and `create_texture` return a `Result`, and so does everything that needs them. The renderer gives up the frame, frees all caches and layers, and works again in the next one. A test lets every single allocation of all scenes fail once.

**Cost:** nothing is drawn in that frame. Drawing without the part that did not fit would be nicer, but hard to get right for something so rare.

**Not possible on the web,** where the answer comes too late.

## D33. Names, and what is public

**Only `pwart` is public.** At first, it passed on everything from the crates behind it, including the numbers of recorded commands and the keys of caches. Now it lists what belongs to the API, and the inside can change freely. `display_list` is the exception for those who write a renderer or a tool.

**Names** follow Skia and the HTML canvas where both agree, because many people know them: `save`, `restore`, `concat`, `clip_rect`, `draw_rrect`. Apart from that:

- A name says what something is without its module. `Style` became `PaintStyle`, and `Stop` became `ColorStop`.
- `with_...` returns a changed copy. On `Canvas`, `with_save` and `with_layer` run a function instead, and close what they opened.
- `Paint::solid`, not `Paint::fill`, because the same paint can also draw lines.
- Lengths are in local units, angles in radians, and blurs are standard deviations. Everything else has it in its name, or in its comment.
- What can fail for a reason returns a `Result` with that reason. `Option` is for "there is none".

**Arguments that nobody needs are gone.** `Canvas::new` took a rect that no renderer ever looked at.

**Not required:** a comment for every single item. "The width" does not help anyone, and hides the comments that matter.

## D34. Bolder text is a stroke that fills

Text looked thinner than in Chrome on macOS. Measurements with Chrome 159 showed why: with `-webkit-font-smoothing: antialiased`, it has the same amount of ink as pwart, within 1% from 24 pixels on. Without, macOS makes the letters thicker, by about the same number of pixels for all large sizes, and more for light colors.

**Chosen:** `Stroke::with_fill`, and a function with the measured widths. Text, paths and boxes share it, and caches, bounds and damage treat it like every other stroke. It also makes a bold font from a normal one.

**Not chosen:**

- *A curve for the coverage of pixels,* as for contrast. It changes only the pixels at the edges, and cannot make large letters thicker.
- *A field in `GlyphRun`.* The width depends on the color, which belongs to the paint.
- *Doing it always on macOS.* The same picture has to look the same everywhere, or reference images are worth nothing.

**The inside and the stroke are counted separately.** The rasterizer counts how often a path goes around a place. Strokes always go around in the same direction, paths in either. With a common number, a path in the other direction would cancel its stroke and leave holes. The compute shader has only one number, so the CPU makes these masks.
