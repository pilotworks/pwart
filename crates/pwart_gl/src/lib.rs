//! **Reserved, nothing works yet.** The place for a backend that uses OpenGL and OpenGL ES,
//! for old devices that have nothing else.
//!
//! This one needs more than an implementation of `pwart_hal::Backend`:
//!
//! - **Storage buffers.** The renderer keeps its tables in seven of them. OpenGL 4.3 has
//!   them, but OpenGL ES 3.1 does not promise any for fragment shaders, and neither WebGL2 nor
//!   OpenGL on macOS has them at all. Those would need the tables in textures, and a second
//!   way to read them in the shaders. See D9 in `docs/decisions.md`.
//! - **Shaders:** GLSL, which `naga` writes.
//! - **Coordinates:** the first row of a texture is at the bottom. Drawing has to be flipped,
//!   and reading back as well.
//! - **State** is global, so whoever else uses the context has to restore it.
//! - **Memory** in use is no problem: `glBufferData` gives a buffer new memory.
