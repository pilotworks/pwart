# pwart

A general-purpose, cross-platform 2D graphics library that runs on the GPU, written in Rust. It follows Skia's architecture: Canvas API, paths, paints, text, layers and filters, on top of exchangeable backends for each graphics API.

It is meant for anything that draws in 2D: app UIs, editors, charts, 2D games, browsers. A custom browser is the first user and helps decide what gets built first, but the library knows nothing about HTML or CSS.

> **Status: M10 is written, except for phones and bindings for other languages.** `Canvas` draws text with color emoji, and fills or strokes rounded rects and arbitrary paths, with colors, gradients and images. It supports nested clips, layers with group opacity, all blend modes of CSS, box shadows, blurs and the other filters of CSS, any affine transform, layers that turn in space, variable and color fonts, small programs as paints, and wide color, on the GPU and on the CPU. Long pages scroll at 120 Hz on the development machine, because finished parts are kept as tiles. Everything below is a goal. Actual progress is tracked in the [roadmap](docs/roadmap.md) and [parity](docs/parity.md).

## Goals

- Learn in depth: write the rasterizer, stroker, batching, atlas and shaders instead of calling existing libraries.
- Correct first, fast second. A CPU renderer serves as the reference for checking GPU output.
- One API and the same output on desktop, web and mobile, within a small tolerance between GPUs.
- Cover general 2D drawing: shapes, paths, text, images, gradients, shadows, clips, layers, filters.
- Embed into Rust applications through a small API that does not depend on a windowing library. Bindings for other languages come once the API is stable.

## Non-goals

- API compatibility with Skia, or matching it pixel for pixel.
- HTML, CSS, layout and line breaking. The host application does that and sends drawing commands down.
- PDF or SVG export, image and video decoding. The host provides decoded pixels. The PNGs inside emoji fonts are the one exception.
- 3D rendering. A host can draw 3D with Metal or `wgpu` on the same device and use pwart for the 2D on top.

## Architecture at a glance

```text
Canvas ──records──> Picture (immutable display list)
                       │
              ┌────────┴─────────┐
              ↓                  ↓
       GPU renderer         CPU renderer
       (product)            (reference)
              │
   resolve clips/transforms → split passes → batch → Backend
                                                        │
                        ┌──────────┬──────────┬─────────┴─┬──────────┐
                        ↓          ↓          ↓           ↓          ↓
                      Metal      wgpu      Vulkan       D3D12     OpenGL
                     (works)    (works)  (reserved)  (reserved)  (reserved)
```

## Platforms

| Platform | Graphics API | Status |
|---|---|---|
| macOS | Metal directly, or through `wgpu` | Development platform |
| Linux | Vulkan through `wgpu` | All tests pass in CI on lavapipe, which is software; never run on a real GPU |
| Windows | D3D12 or Vulkan through `wgpu` | All tests pass in CI on D3D12 with WARP, which is software; never run on a real GPU |
| Web | WebGPU through `wgpu` | Runs in Chromium on macOS, all scenes correct; other browsers untested |
| iOS | Metal directly, or through `wgpu` | Untested |
| Android | Vulkan through `wgpu` | Untested |

The [roadmap](docs/roadmap.md#platform-support) says when each one gets verified. WebGL2 is not supported, see [D9](docs/decisions.md#d9-data-in-tables-instances-hold-only-indices).

## Documentation

| Document | Contents |
|---|---|
| [Architecture](docs/architecture.md) | Crates, the life of a frame, batching, clips, paths, text, layers |
| [Guide](docs/guide.md) | How to draw with pwart, step by step. Start here |
| [API](docs/api.md) | Public API design and the semantics of each operation |
| [Design decisions](docs/decisions.md) | What was chosen, why, and when to revisit it |
| [Roadmap](docs/roadmap.md) | Milestones, what to write by hand, and completion criteria |
| [Parity](docs/parity.md) | Feature coverage compared with Skia and the needs of CSS |
| [Testing](docs/testing.md) | Image comparison, CPU/GPU cross-checks, fuzzing, benchmarks |
| [Performance](docs/performance.md) | Measurements, what they led to, and what is still slow |
| [Changes](CHANGELOG.md) | What is new in each version |
| [Releasing](docs/releasing.md) | How to publish a version |
| [Learning](docs/learning.md) | Background knowledge and reading for each milestone |

[CLAUDE.md](CLAUDE.md) holds the working conventions of this repo for Claude Code.

## Getting started

Open a window (left and right arrows switch scenes, Esc quits):

```bash
cargo run -p pwart_viewer
```

The scenes `card` and `chart` show what it looks like when put together. A long page to scroll through, and a small program for notes:

```bash
cargo run --release -p pwart_viewer -- page
```

```bash
cargo run --release -p pwart_notes
```

A page of HTML and CSS, laid out and drawn without a browser. `R` reads the file again:

```bash
cargo run --release -p pwart_page -- page.html
```

Show any text in the fonts of the system:

```bash
cargo run -p pwart_viewer -- --text "Tiếng Việt 😀 漢字"
```

Render a scene to a PNG without a window:

```bash
cargo run -p pwart_viewer -- card --png out.png
```

Add `--cpu` to use the CPU reference renderer. An unknown scene name prints the list of scenes.

Requirements: stable Rust and a GPU supported by `wgpu`.

## License

Either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), whichever you prefer.

Unless you say otherwise, anything that you contribute to pwart is licensed in the same way, without further conditions.
