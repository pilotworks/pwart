//! Backend that calls Metal directly, for macOS and iOS. Empty on other platforms.
//!
//! What `wgpu` does behind the scenes has to be done by hand here:
//!
//! - **Memory that is in use.** The CPU can write into buffers while the GPU reads
//!   them. A buffer therefore switches to other memory with every write, see
//!   `buffer.rs`. Textures are written by the GPU, in order with everything else.
//! - **Shaders.** They are translated from WGSL with `naga`, see `shader.rs`.
//! - **Bindings.** Metal has no groups, just numbered slots for all of a pipeline.
//!
//! Dependencies between passes and copies need no work: Metal tracks them itself.
#![cfg(target_vendor = "apple")]

mod backend;
mod buffer;
mod commands;
mod shader;

pub use backend::{
    MetalBackend, MetalBindGroup, MetalComputePipeline, MetalLayout, MetalPipeline, MetalTexture,
};
pub use buffer::MetalBuffer;
pub use commands::{MetalEncoder, MetalPass};
/// Re-exported so hosts always use the same version as the backend.
pub use objc2_metal;
pub use shader::MetalShader;

/// Metal numbers the slots of a pipeline from 0 to 30. Every group gets ten of them, so
/// they do not depend on what else is in a pipeline.
const SLOTS_PER_GROUP: usize = 10;

/// The last two are behind the three groups that fit.
const INSTANCE_SLOT: usize = 30;

/// `naga` wants to know the sizes of all arrays in buffers, even if nothing uses them.
const ARRAY_SIZES_SLOT: usize = 29;

fn slot(group: usize, binding: usize) -> usize {
    assert!(
        binding < SLOTS_PER_GROUP && group * SLOTS_PER_GROUP + binding < ARRAY_SIZES_SLOT,
        "no slot for binding {binding} of group {group}"
    );
    group * SLOTS_PER_GROUP + binding
}
