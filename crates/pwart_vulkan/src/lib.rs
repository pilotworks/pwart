//! **Reserved, nothing works yet.** The place for a backend that calls Vulkan directly, for
//! Linux, Android and Windows. Until it exists, `pwart_wgpu` covers these platforms.
//!
//! What implementing `pwart_hal::Backend` takes here:
//!
//! - **Shaders:** SPIR-V, which `naga` writes.
//! - **Bind groups:** descriptor sets, with a dynamic offset for `Binding::Uniform`. They can
//!   be used one to one.
//! - **Dependencies** between passes and copies are the largest part of the work. Vulkan
//!   wants a barrier with a layout transition whenever a texture changes its role, so every
//!   texture has to remember what it was last used for.
//! - **Memory:** buffers have to change places with every write, as in `pwart_metal`. Memory
//!   should be allocated in large blocks, because the number of allocations is limited.
//! - **Clip space:** y points down. A viewport with a negative height corrects that.
//! - **`wait` and `is_lost`:** fences, and `VK_ERROR_DEVICE_LOST`.
