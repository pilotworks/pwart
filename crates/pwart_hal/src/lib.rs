//! What pwart needs from a GPU, and nothing more.
//!
//! The renderer is written against [`Backend`]. Every graphics API gets a crate of its
//! own that implements it, so none of them is special, and hosts can bring theirs.
//!
//! The model is the smallest common part of Metal, Vulkan, Direct3D 12 and WebGPU:
//! render passes with one color target, pipelines that are created up front, and
//! groups of resources. Compute shaders are optional. There are no samplers, depth buffers
//! or explicit barriers, because the renderer uses none.
#![forbid(unsafe_code)]

use std::{fmt, ops::Range, time::Duration};

/// A graphics API together with a device to use it on. Cloning gives another handle to
/// the same device.
///
/// **Order.** Work happens in the order of `submit`. Writes to buffers and textures
/// take effect before the next submission, and never disturb work that was submitted
/// earlier. Write everything before recording the commands that use it.
///
/// **Coordinates.** The first pixel of a texture is at the top left, and so is that of a
/// target. Clip space goes from -1 to 1 with y pointing up.
///
/// **Mistakes** such as reading outside of a buffer are bugs in the renderer, which
/// makes all indices itself. Backends do not have to check for them on the GPU. On the
/// CPU, they may panic.
pub trait Backend: Clone + 'static {
    type Buffer: 'static;
    type Texture: Texture;
    type BindGroupLayout: Clone + 'static;
    type BindGroup: 'static;
    type Shader: 'static;
    type Pipeline: 'static;
    type ComputePipeline: 'static;
    /// Commands that are being recorded.
    type Encoder;
    /// A render pass that is being recorded. Ends when it is dropped.
    type Pass<'e>: RenderPass<Self>;

    /// What it can do. Never changes.
    fn capabilities(&self) -> Capabilities;

    /// Whether resources of one can be used with the other.
    fn is_same_device(&self, other: &Self) -> bool;

    /// True when the device stopped working and everything on it is gone. Calls are
    /// still allowed, but have no effect.
    fn is_lost(&self) -> bool;

    /// Memory can run out at any time, because other programs use it as well. The renderer
    /// then frees what it can. On the web, that only becomes known later, and the device is
    /// lost.
    fn create_buffer(
        &self,
        label: &str,
        usage: BufferUsage,
        size: u64,
    ) -> Result<Self::Buffer, OutOfMemory>;

    /// Replaces the content of a buffer. What comes after `data` becomes undefined,
    /// which allows backends to switch to other memory instead of waiting for the GPU.
    fn write_buffer(&self, buffer: &Self::Buffer, data: &[u8]);

    fn create_texture(
        &self,
        descriptor: &TextureDescriptor<'_>,
    ) -> Result<Self::Texture, OutOfMemory>;

    /// `data` has the given width and height, without gaps between rows.
    fn write_texture(
        &self,
        texture: &Self::Texture,
        place: Place,
        width: u32,
        height: u32,
        data: &[u8],
    );

    /// The binding number of each resource is its index in `bindings`.
    fn create_bind_group_layout(&self, label: &str, bindings: &[Binding]) -> Self::BindGroupLayout;

    /// `resources` match the bindings of the layout. A group keeps its resources alive,
    /// and always refers to the current content of its buffers.
    fn create_bind_group(
        &self,
        label: &str,
        layout: &Self::BindGroupLayout,
        resources: &[Resource<'_, Self>],
    ) -> Self::BindGroup;

    /// Only for shaders of pwart, so a mistake in one is a bug and may panic.
    fn create_shader(&self, source: &ShaderSource<'_>) -> Self::Shader;

    /// Slow, so never call it during a frame.
    fn create_pipeline(&self, descriptor: &PipelineDescriptor<'_, Self>) -> Self::Pipeline;

    /// Only called if `Capabilities::has_compute`. Slow, like `create_pipeline`.
    fn create_compute_pipeline(
        &self,
        descriptor: &ComputePipelineDescriptor<'_, Self>,
    ) -> Self::ComputePipeline;

    fn create_encoder(&self) -> Self::Encoder;

    fn begin_pass<'e>(
        &self,
        encoder: &'e mut Self::Encoder,
        label: &str,
        target: &Self::Texture,
        load: Load,
    ) -> Self::Pass<'e>;

    /// Both textures have the same format and are not the same.
    fn copy_texture(
        &self,
        encoder: &mut Self::Encoder,
        from: (&Self::Texture, Place),
        to: (&Self::Texture, Place),
        size: Extent,
    );

    /// Runs a compute shader with this many workgroups along x and y. The group has the
    /// number 0. Commands that are recorded later see the results.
    fn compute(
        &self,
        encoder: &mut Self::Encoder,
        label: &str,
        pipeline: &Self::ComputePipeline,
        group: &Self::BindGroup,
        workgroups: [u32; 2],
    );

    /// Copies pixels from a buffer with `BufferUsage::Output`. `offset` and `row_bytes` are
    /// multiples of 256.
    fn copy_buffer_to_texture(
        &self,
        encoder: &mut Self::Encoder,
        from: (&Self::Buffer, u64),
        row_bytes: u32,
        to: (&Self::Texture, Place),
        width: u32,
        height: u32,
    );

    /// Does not wait for the GPU. A frame can consist of several submissions;
    /// `ends_frame` marks the last one.
    fn submit(&self, encoder: Self::Encoder, ends_frame: bool);

    /// Measures how long the GPU works on each frame from now on, if it can.
    fn start_timing(&self);

    /// The time between the beginning and the end of a recent frame on the GPU. Returns
    /// each result once, some time after the frame was submitted.
    fn take_gpu_time(&self) -> Option<Duration>;

    /// Waits until everything that was submitted is done. Not for use in a frame, and
    /// not possible on the web.
    fn wait(&self);

    /// Copies a texture to the CPU, without gaps between rows. Waits for the GPU, with
    /// the same restrictions as `wait`.
    fn read_texture(&self, texture: &Self::Texture) -> Result<Vec<u8>, BackendError>;
}

/// Handle to a texture. Cloning does not copy any pixels.
pub trait Texture: Clone + 'static {
    fn width(&self) -> u32;
    fn height(&self) -> u32;
    /// 1 unless it is an array.
    fn layers(&self) -> u32;
    fn format(&self) -> TextureFormat;
    /// Whether `copy_texture` and `read_texture` can read from it.
    fn is_copyable(&self) -> bool;
}

/// Commands within a render pass.
pub trait RenderPass<B: Backend> {
    fn set_pipeline(&mut self, pipeline: &B::Pipeline);

    /// `offset` in bytes is for the uniform buffer of the group, if it has one. Groups
    /// stay set when the pipeline changes.
    fn set_bind_group(&mut self, index: u32, group: &B::BindGroup, offset: u32);

    /// Holds the data of each instance.
    fn set_instance_buffer(&mut self, buffer: &B::Buffer);

    /// Clip space covers this part of the target, from its corner on. Pixels outside
    /// are not drawn. All of the target if never called.
    fn set_viewport(&mut self, width: u32, height: u32);

    /// Draws triangles.
    fn draw(&mut self, vertices: u32, instances: Range<u32>);
}

/// Limits that the renderer has to respect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Width and height.
    pub max_texture_size: u32,
    pub max_texture_layers: u32,
    /// For `BufferUsage::Uniform` and `Vertex`, in bytes.
    pub max_buffer_size: u64,
    pub max_storage_buffer_size: u64,
    /// Offsets into uniform buffers must be a multiple of this.
    pub uniform_alignment: u32,
    /// Whether `compute` and everything that belongs to it works. Without it, the CPU does
    /// that work.
    pub has_compute: bool,
}

impl Capabilities {
    /// What WebGPU guarantees everywhere. Backends can use this even if the device can do
    /// more, so that a picture is not refused on one platform only.
    pub const PORTABLE: Self = Self {
        max_texture_size: 8192,
        max_texture_layers: 256,
        max_buffer_size: 256 << 20,
        max_storage_buffer_size: 128 << 20,
        uniform_alignment: 256,
        has_compute: true,
    };
}

/// What a buffer is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferUsage {
    Uniform,
    /// Read-only in shaders.
    Storage,
    Vertex,
    /// Written by compute shaders, and then copied.
    Output,
}

/// How pixels are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureFormat {
    R8Unorm,
    Rgba8Unorm,
    Bgra8Unorm,
    Rgba16Float,
    /// The renderer refuses to draw into this and the next one. Hosts still meet them
    /// when they set up a window.
    Rgba8UnormSrgb,
    Bgra8UnormSrgb,
}

impl TextureFormat {
    pub const fn bytes_per_pixel(self) -> u32 {
        match self {
            Self::R8Unorm => 1,
            Self::Rgba8Unorm | Self::Bgra8Unorm | Self::Rgba8UnormSrgb | Self::Bgra8UnormSrgb => 4,
            Self::Rgba16Float => 8,
        }
    }

    pub const fn is_srgb(self) -> bool {
        matches!(self, Self::Rgba8UnormSrgb | Self::Bgra8UnormSrgb)
    }
}

/// Every texture can be written to and bound to a shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureDescriptor<'a> {
    pub label: &'a str,
    pub width: u32,
    pub height: u32,
    /// `None` for a plain texture, which is not the same as an array with one layer.
    pub layers: Option<u32>,
    pub format: TextureFormat,
    /// Whether render passes can draw into it.
    pub is_target: bool,
}

/// A pixel in a texture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub x: u32,
    pub y: u32,
    pub layer: u32,
}

/// Size of a part of a texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extent {
    pub width: u32,
    pub height: u32,
    pub layers: u32,
}

/// What a shader finds at a binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    /// With an offset that is given when the group is set. At most one per group.
    Uniform,
    /// A read-only array.
    Storage,
    /// Read with `textureLoad` in the fragment stage. Never filtered.
    Texture,
    TextureArray,
    /// An array that a compute shader writes.
    Output,
}

/// Something to put into a bind group.
pub enum Resource<'a, B: Backend> {
    /// Part of a buffer with this size in bytes, beginning at the offset given later.
    Uniform(&'a B::Buffer, u64),
    /// All of a buffer. Also for `Binding::Output`.
    Storage(&'a B::Buffer),
    Texture(&'a B::Texture),
}

/// Shaders are written once, in WGSL. Backends translate them into what their API
/// wants, for example with `naga`.
#[derive(Clone, Copy, Debug)]
pub struct ShaderSource<'a> {
    pub label: &'a str,
    pub wgsl: &'a str,
}

/// Everything that does not change while drawing with a pipeline.
pub struct PipelineDescriptor<'a, B: Backend> {
    pub label: &'a str,
    pub shader: &'a B::Shader,
    pub vertex_entry: &'a str,
    pub fragment_entry: &'a str,
    /// The index of a layout is the number of its group.
    pub layouts: &'a [&'a B::BindGroupLayout],
    /// Attributes of an instance, one after the other without gaps. The index is the
    /// location in the shader.
    pub attributes: &'a [Attribute],
    pub target_format: TextureFormat,
    /// `None` replaces what is in the target.
    pub blend: Option<Blend>,
}

/// The same for compute shaders.
pub struct ComputePipelineDescriptor<'a, B: Backend> {
    pub label: &'a str,
    pub shader: &'a B::Shader,
    pub entry: &'a str,
    pub layout: &'a B::BindGroupLayout,
}

/// Data of an instance that the vertex shader gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attribute {
    Float32x4,
    Uint32,
    Uint32x4,
    Sint32x2,
}

impl Attribute {
    /// In bytes.
    pub const fn size(self) -> u64 {
        match self {
            Self::Uint32 => 4,
            Self::Sint32x2 => 8,
            Self::Float32x4 | Self::Uint32x4 => 16,
        }
    }
}

/// `source * source_factor + target * target_factor`, for color and alpha alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Blend {
    pub source: BlendFactor,
    pub target: BlendFactor,
}

/// What a color is multiplied with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendFactor {
    Zero,
    One,
    OneMinusSourceAlpha,
    TargetAlpha,
    OneMinusTargetAlpha,
}

/// What a pass begins with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Load {
    /// What is in the target already.
    Keep,
    /// Red, green, blue and alpha, as they are stored.
    Clear([f64; 4]),
}

/// The GPU has no memory left for something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutOfMemory;

impl fmt::Display for OutOfMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the GPU is out of memory")
    }
}

impl std::error::Error for OutOfMemory {}

/// Something went wrong in the graphics API, in its own words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendError(pub String);

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BackendError {}
