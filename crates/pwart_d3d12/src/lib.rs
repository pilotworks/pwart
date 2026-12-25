//! **Reserved, nothing works yet.** The place for a backend that calls Direct3D 12
//! directly, for Windows. Until it exists, `pwart_wgpu` covers this platform.
//!
//! What implementing `pwart_hal::Backend` takes here:
//!
//! - **Shaders:** HLSL, which `naga` writes, compiled with DXC.
//! - **Bind groups:** tables in the root signature. `Binding::Uniform` becomes a root
//!   constant buffer view, which takes an address and therefore any offset.
//! - **Dependencies:** resource barriers, as in Vulkan.
//! - **Memory:** buffers in the upload heap that change places with every write, as in
//!   `pwart_metal`. Rows of data for textures begin at multiples of 256 bytes.
//! - **The first instance** of a draw call is not part of the instance number in shaders.
//!   The shaders of pwart do not use that number.
//! - **`wait` and `is_lost`:** fences, and `DXGI_ERROR_DEVICE_REMOVED`.
