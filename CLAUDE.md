# CLAUDE.md

pwart is a general-purpose, cross-platform 2D graphics library on the GPU, written in Rust and following Skia's architecture. A custom browser is its first user, but nothing browser-specific belongs in the library.

**Status: M1 to M10 are written and pass on macOS, except for iOS and Android in M8, and the C ABI and HDR images in M10. CI is green on macOS, Linux and Windows, the latter two with software GPUs. The renderer draws through backends: `wgpu` and Metal work, places for Vulkan, Direct3D 12 and OpenGL are reserved. `pwart_notes` is the first real program that uses it, and `pwart_page` shows simple HTML pages. Works in a browser on macOS. Open: real GPUs other than Apple's.** Update this line when a milestone is done.

## How to work here

- Claude writes the code, including the core algorithms. The repo owner reads it to learn, so clarity beats cleverness.
- Core algorithms are written in this repo instead of pulled in as a dependency; `docs/roadmap.md` lists them per milestone.
- When explaining, say why this approach was chosen and where the alternatives break.

## Read before changing

- Overall design: `docs/architecture.md`
- Adding or changing a public function: `docs/api.md`, and D33 in `docs/decisions.md` about names. New public items have to be listed in `crates/pwart/src/lib.rs`
- Changing a design choice: `docs/decisions.md`
- Current work and completion criteria: `docs/roadmap.md`
- Making something faster: `docs/performance.md`
- Adding a graphics API: `crates/pwart_hal/src/lib.rs`, and the crate reserved for it

## Commands

```bash
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo run -p pwart --example shapes                           # also text, effects, window
cargo run -p pwart_viewer
cargo run -p pwart_viewer -- card --png out.png              # add --cpu for the reference
cargo run -p pwart_viewer -- --text "Tiếng Việt 😀"           # any text in system fonts
cargo run --release -p pwart_viewer -- page                  # a long page to scroll
cargo run -p pwart_viewer -- card --backend wgpu             # or metal, the default on macOS
cargo run -p pwart_notes                                     # a small real program
cargo run -p pwart_page -- page.html                         # HTML and CSS; an example without a file
cargo run --release -p pwart_bench -- metal                  # times on CPU and GPU; or wgpu
cargo run -p pwart_viewer -- wide_color --wide                # wide color and HDR, only with Metal
cargo run -p pwart_fuzz -- canvas 60                         # look for crashes; all targets without a name
cargo run -p pwart_raster --example update_references        # after an intended change; look at the images
cargo check -p pwart --target wasm32-unknown-unknown
./crates/pwart_web/build.sh                                  # the same in a browser, see docs/testing.md
```

## Architectural invariants

Violating any of these is a bug, even when the tests are green:

1. **`Canvas` only records commands.** It never allocates GPU resources, never submits, and does not depend on `wgpu`.
2. **`Picture` is immutable and `Send + Sync`.** Caching relies on this.
3. **No graphics API appears outside of its backend** (`pwart_wgpu`, `pwart_metal`, ...) and the window code in `pwart_host/src/surface`. `pwart_gpu` only knows `pwart_hal`.
4. **The result must look as if drawn sequentially.** Reorder only when it provably changes no pixel.
5. **Colors inside the pipeline are always premultiplied and sRGB-encoded.** Convert only at the API boundary and at upload.
6. **Render targets use a `Unorm` format, never `UnormSrgb`.** An sRGB format makes the hardware blend in linear space, which differs from CSS.
7. **Units are always explicit:** local, device or atlas. Never mix them in one variable; add a `_local`, `_device` or `_atlas` suffix where confusion is likely.
8. **Bad input must not panic.** NaN, infinity, empty rects, singular matrices: handle them as described in `docs/api.md`.
9. **Never create a pipeline in the middle of a frame.** Create them when the renderer is initialized.
10. **Every platform stays possible.** Follow the rules under Platform support in `docs/roadmap.md`: default WebGPU limits, no blocking while rendering, no file, font or window access in the library.

## Code conventions

- All library crates use `#![forbid(unsafe_code)]`, except for backends that call a C API, such as `pwart_metal`. Elsewhere, every `unsafe` block has a `// SAFETY:` comment.
- Structs shared with WGSL use `#[repr(C)]` and `bytemuck`, with a test that checks size and offsets. Note that `vec3` in WGSL is aligned to 16 bytes.
- Do not allocate per draw command in a loop when the previous frame's buffers can be reused.
- Shaders live in their own `.wgsl` files, not in Rust strings.
- A new dependency needs a clear reason; record it in `docs/decisions.md` if it is part of the core.
- Documentation, identifiers, comments and commit messages are written in English.

## Adding a drawing feature

1. Settle the semantics in `docs/api.md`, including edge cases. For features that serve CSS, read the spec instead of working from memory.
2. Add the command to the display list.
3. Implement it in the CPU renderer first and look at the image.
4. Implement it in the GPU renderer and compare with the CPU.
5. Add test scenes to `crates/pwart_testing/src/scenes.rs`, including cases with a transform, a clip and alpha.
6. Update `docs/parity.md`.

## Reporting results

- Do not write down performance numbers that were not measured. Include the command, commit, machine and GPU.
- Do not update reference images or loosen tolerances just to turn a test green. Say why the image changed.
- For visual changes, open the resulting image and look at it; do not rely on tests alone.
- Performance work needs a benchmark before and after, run in turns under the same conditions.
