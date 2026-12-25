# CLAUDE.md

pwart is a general-purpose, cross-platform 2D graphics library on the GPU, written in Rust and following Skia's architecture. A custom browser is its first user, but nothing browser-specific belongs in the library.

**Status: working on M0.** The scaffold is in place; `triangle.wgsl` and `rect.wgsl` are the repo owner's exercises, do not write them for the owner. Update this line when M0 is done.

## This is a learning project

- The repo owner wants to write the core algorithms. The **Write by hand** items in `docs/roadmap.md` are theirs: set up the scaffold, function signatures and tests, explain the trade-offs, then let them write it. Only write it for them when asked.
- Plumbing (windowing, `wgpu` setup, test loading, CI) is fine to do directly.
- When explaining, say why this approach was chosen and where the alternatives break.

## Read before changing

- Overall design: `docs/architecture.md`
- Adding or changing a public function: `docs/api.md`
- Changing a design choice: `docs/decisions.md`
- Current work and completion criteria: `docs/roadmap.md`

## Commands

```bash
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo run -p pwart_viewer
```

## Architectural invariants

Violating any of these is a bug, even when the tests are green:

1. **`Canvas` only records commands.** It never allocates GPU resources, never submits, and does not depend on `wgpu`.
2. **`Picture` is immutable and `Send + Sync`.** Caching relies on this.
3. **`wgpu` types appear only in `pwart_gpu`** and in the setup code of `pwart_viewer`.
4. **The result must look as if drawn sequentially.** Reorder only when it provably changes no pixel.
5. **Colors inside the pipeline are always premultiplied and sRGB-encoded.** Convert only at the API boundary and at upload.
6. **Render targets use a `Unorm` format, never `UnormSrgb`.** An sRGB format makes the hardware blend in linear space, which differs from CSS.
7. **Units are always explicit:** local, device or atlas. Never mix them in one variable; add a `_local`, `_device` or `_atlas` suffix where confusion is likely.
8. **Bad input must not panic.** NaN, infinity, empty rects, singular matrices: handle them as described in `docs/api.md`.
9. **Never create a pipeline in the middle of a frame.** Create them when the renderer is initialized.
10. **Every platform stays possible.** Follow the rules under Platform support in `docs/roadmap.md`: default WebGPU limits, no blocking while rendering, no file, font or window access in the library.

## Code conventions

- `pwart_core`, `pwart_raster` and `pwart_text` use `#![forbid(unsafe_code)]`. Elsewhere, every `unsafe` block has a `// SAFETY:` comment.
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
5. Add test scenes, including cases with a transform, a clip and alpha.
6. Update `docs/parity.md`.

## Reporting results

- Do not write down performance numbers that were not measured. Include the command, commit, machine and GPU.
- Do not update reference images or loosen tolerances just to turn a test green. Say why the image changed.
- For visual changes, open the resulting image and look at it; do not rely on tests alone.
- Performance work needs a benchmark before and after.
