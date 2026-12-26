# pwart

2D graphics on the GPU, written in Rust and in the style of Skia: shapes, paths, text with color emoji, images, gradients, shadows, layers, blend modes and filters. For user interfaces, editors, charts, games, or a browser.

**This is an alpha version.** The API can still change. It has been used on macOS, where it draws with Metal or `wgpu`. On Linux and Windows, all tests pass, but only on GPUs in software so far. It also runs in Chromium with WebGPU. iOS and Android have not been tried.

```toml
[dependencies]
pwart = "=0.1.0-alpha.1"
```

```rust
use pwart::{Canvas, Color, Paint, Point, RRect, Rect};

let mut canvas = Canvas::new();
let button = RRect::uniform(Rect::from_xywh(20.0, 20.0, 160.0, 48.0), 12.0);
canvas.draw_rrect(&button, &Paint::solid(Color::from_rgba8(0x33, 0x66, 0xff, 0xff)));
canvas.draw_circle(Point::new(44.0, 44.0), 8.0, &Paint::solid(Color::WHITE));
let picture = canvas.finish();

// On the CPU. For the GPU, see the guide.
let image = pwart::raster::render(&picture, 200, 88, Some(Color::WHITE));
assert_eq!(image.pixel(100, 44), [0x33, 0x66, 0xff, 0xff]);
```

- [Guide](https://github.com/pilotworks/pwart/blob/main/docs/guide.md): how to draw, step by step
- [API](https://github.com/pilotworks/pwart/blob/main/docs/api.md): exact meaning of everything, and what is stable
- [Examples](https://github.com/pilotworks/pwart/blob/main/crates/pwart/examples): shapes, text, effects, a window
- [Changes](https://github.com/pilotworks/pwart/blob/main/CHANGELOG.md)

pwart draws. Windows, finding fonts, line breaks and layout are up to your program.

| Feature | Default | |
|---|---|---|
| `wgpu` | yes | Vulkan, Direct3D 12, Metal, WebGPU |
| `metal` | yes | Metal directly, only on platforms of Apple |

Needs Rust 1.90. The crates `pwart_core`, `pwart_gpu` and so on are internal: use only this one.

## License

Either of Apache License 2.0 or MIT, whichever you prefer.
