# Changes

What a program that uses `pwart` has to know. How versions are numbered is in [API](docs/api.md#stability).

## Not released yet

- `GlyphRun::intercepts` tells where glyphs cross a horizontal band, for underlines that do not run through them.
- `ShapedText::position_of` and `index_at` also work for text from right to left. Before, their results were wrong.
- **Breaking:** `ShapedText` has a new field, `direction`. Only programs that build one themselves have to change.

## 0.1.0-alpha.1 (26 December 2026)

The first version.

- `Canvas` records rects, rounded rects, circles, paths, text, images and box shadows into a `Picture`, with transforms, clips, layers, blend modes, filters and layers in space.
- Colors, gradients, images and programs as paints. Strokes with dashes, and strokes that fill.
- Text with ligatures, accents, variable fonts, color emoji and color fonts. Bold and slanted text from normal fonts.
- Union, intersection and difference of paths.
- `gpu::Renderer` draws with `wgpu` or Metal, whole or in tiles for scrolling. Wide color and HDR with Metal.
- `raster` draws the same on the CPU.

Known limits:

- Never run on a real GPU of another maker than Apple, and never on iOS or Android.
- No bindings for other languages, no images with more than 8 bits, no PDF or SVG.
- Right-to-left text works for a single run. Mixed directions, fallback fonts and line breaks are up to the program.
