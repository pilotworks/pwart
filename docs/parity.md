# Parity

This table is the only place that records which features actually work.

**Legend:** ⬜ not started · 🟨 partial · ✅ done and tested · ➖ will not do

"Done" means it works on both CPU and GPU and has a test scene.

## Compared with Skia

| Feature | Skia | CPU | GPU | Milestone |
|---|---|---|---|---|
| Command recording | `SkPicture` | ✅ | ✅ | M1 |
| Rect | `drawRect` | ✅ | ✅ | M1 |
| Affine transform | `concat` | ✅ | ✅ | M1 |
| Rrect, area between two rrects | `drawRRect`, `drawDRRect` | ✅ | ✅ | M2 |
| Linear, radial, conic gradients | `SkGradientShader` | ✅ | ✅ | M2 |
| Gradients between two circles | `MakeTwoPointConical` | ✅ | ✅ | M10 |
| Images, smooth at any size | `drawImageRect` | ✅ | ✅ | M2, M8 |
| Rect and rrect clips | `clipRect`, `clipRRect` | ✅ | ✅ | M2 |
| Path fill | `drawPath` | ✅ | ✅ | M3, M9 |
| Pictures inside of pictures | `drawPicture` | ✅ | ✅ | M9 |
| Path clip | `clipPath` | ✅ | ✅ | M3 |
| Glyphs (no hinting) | `drawGlyphs` | ✅ | ✅ | M4 |
| Layers | `saveLayer` | ✅ | ✅ | M5 |
| Blend modes (all but `kModulate`) | `SkBlendMode` | ✅ | ✅ | M5 |
| Strokes, dashes | `SkPaint`, `SkDashPathEffect` | ✅ | ✅ | M6 |
| Stroke and fill, bolder text | `kStrokeAndFill_Style`, `SkFont::setEmbolden` | ✅ | ✅, masks always made on the CPU | M10 |
| Box shadows | `SkRRectBlur` | ✅ | ✅ | M7 |
| Blur, drop shadow, color matrix | `SkImageFilter`, `SkColorFilter` | ✅ | ✅ | M7 |
| Backdrop filters | `SaveLayerRec::fBackdrop` | ✅ | ✅ | M7 |
| Variable fonts | `SkFontArguments` | ✅ | ✅ | M10 |
| Color fonts, `COLR` 0 and 1 | `SkFont` | ✅ | ✅ | M10 |
| Path boolean operations | `SkPathOps` | ✅ | ➖ | M10 |
| Layers in space | `SkM44` | ✅ | ✅ | M10 |
| Custom shaders (without loops) | `SkRuntimeEffect` | ✅ | ✅ | M10 |
| Wide color and HDR (no HDR images; windows only on macOS) | `SkColorSpace` | 🟨 | 🟨 | M10 |
| LCD text | yes | ➖ | ➖ | |
| Paragraphs | `SkParagraph` | ➖ | ➖ | |
| Image decoding | `SkCodec` | ➖ | ➖ | |
| PDF, SVG export | yes | ➖ | ➖ | |

## Backends

Every feature that is done works on both backends, because the renderer is the same.

| Graphics API | Skia | pwart | Tested on |
|---|---|---|---|
| Metal | Graphite, Ganesh | ✅ `pwart_metal` | macOS |
| WebGPU | Graphite, through Dawn | ✅ `pwart_wgpu` | macOS; Linux (lavapipe) and Windows (WARP) in CI; Chromium |
| Vulkan | Graphite, Ganesh | ⬜ `pwart_vulkan` is reserved; works through `wgpu` | |
| Direct3D 12 | Ganesh; Graphite through Dawn | ⬜ `pwart_d3d12` is reserved; works through `wgpu` | |
| OpenGL | Ganesh | ⬜ `pwart_gl` is reserved | |

## Compared with the needs of CSS

| CSS | API used | Status | Milestone |
|---|---|---|---|
| `background-color` | `draw_rect`, `draw_rrect` | ✅ | M2 |
| `border`, one color, solid | `draw_drrect` | ✅ | M2 |
| `border`, different color per side | path clip + `draw_drrect` | ✅ | M3 |
| `border-style: dashed`, `dotted` (the browser fits the dashes to the length) | stroke + dash | ✅ | M6 |
| `background-image`, `<img>` | `Shader::Image`, `draw_image` | ✅ | M2, M8 |
| `overflow: scroll` | `Renderer::render_tiled` | ✅ | M8 |
| `linear-gradient`, `radial-gradient`, `conic-gradient` | `Shader` | ✅ | M2 |
| `overflow: hidden` | `clip_rect`, `clip_rrect` | ✅ | M2 |
| `clip-path` | `clip_path` | ✅ | M3 |
| Text | `draw_glyphs` | ✅ | M4 |
| `text-decoration` (solid lines; `text-decoration-skip-ink` with the places from `intercepts`) | `draw_rect`, `draw_path`, `GlyphRun::intercepts` | 🟨 | M4 |
| `opacity` | `save_layer` | ✅ | M5 |
| `mix-blend-mode` | `save_layer` | ✅ | M5 |
| `box-shadow` | `draw_box_shadow` | ✅ | M7 |
| `text-shadow`, `filter` (all functions except `url()`) | `save_layer` + filter | ✅ | M7 |
| `backdrop-filter` | `filter_backdrop` | ✅ | M7 |
| `mask-image` | `save_layer` with `DstIn` | ✅ | M5 |
| `transform` 2D | `concat` | ✅ | M1 |
| `transform` 3D | `save_layer_3d` | ✅ | M10 |
| `color(display-p3 ...)`, `rec2020` | `Color::from_space` | ✅ | M10 |
| `font-variation-settings`, `font-palette` | `with_variations`, `with_palette` | ✅ | M10 |
| `font-synthesis` | `with_slant`, `Stroke::with_fill` | ✅ | M10 |
| SVG paths, `-webkit-text-stroke` | `draw_path`, `draw_glyphs` | ✅ | M3, M6 |
