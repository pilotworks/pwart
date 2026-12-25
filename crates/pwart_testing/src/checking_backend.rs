//! A backend that draws nothing, but panics when the renderer breaks a rule of
//! `pwart_hal`. Graphics APIs may ignore such mistakes, or only notice some of them.
//! Without a GPU, it is also fast enough to try many thousands of pictures.

use std::{cell::Cell, ops::Range, rc::Rc, time::Duration};

use pwart_hal::{
    Attribute, Backend, BackendError, Binding, BufferUsage, Capabilities,
    ComputePipelineDescriptor, Extent, Load, OutOfMemory, PipelineDescriptor, Place, RenderPass,
    Resource, ShaderSource, Texture, TextureDescriptor, TextureFormat,
};

#[derive(Clone, Default)]
pub struct CheckingBackend {
    /// How many more buffers and textures there is memory for. No limit if `None`.
    room: Rc<Cell<Option<usize>>>,
}

pub struct CheckingBuffer {
    usage: BufferUsage,
    size: u64,
}

#[derive(Clone)]
pub struct CheckingTexture(Rc<TextureInfo>);

struct TextureInfo {
    width: u32,
    height: u32,
    layers: Option<u32>,
    format: TextureFormat,
    is_target: bool,
}

#[derive(Clone)]
pub struct CheckingGroup {
    layout: Rc<[Binding]>,
    /// Size of the part that is visible, and of the whole buffer.
    uniform: Option<(u64, u64)>,
    textures: Vec<CheckingTexture>,
}

pub struct CheckingPipeline {
    layouts: Vec<Rc<[Binding]>>,
    instance_size: u64,
    format: TextureFormat,
}

pub struct CheckingPass {
    target: CheckingTexture,
    pipeline: Option<(Vec<Rc<[Binding]>>, u64)>,
    groups: Vec<Option<CheckingGroup>>,
    instance_bytes: u64,
}

impl CheckingBackend {
    /// Acts as if the memory runs out after this many more buffers and textures.
    pub fn set_room(&self, count: Option<usize>) {
        self.room.set(count);
    }

    fn take_room(&self) -> Result<(), OutOfMemory> {
        match self.room.get() {
            None => Ok(()),
            Some(0) => Err(OutOfMemory),
            Some(count) => {
                self.room.set(Some(count - 1));
                Ok(())
            }
        }
    }

    /// Something to draw into that can also be copied.
    pub fn target(&self, width: u32, height: u32) -> CheckingTexture {
        self.create_texture(&TextureDescriptor {
            label: "target",
            width,
            height,
            layers: None,
            format: TextureFormat::Rgba8Unorm,
            is_target: true,
        })
        .expect("no limit is set yet")
    }
}

impl CheckingTexture {
    fn check_area(&self, place: Place, width: u32, height: u32, layers: u32) {
        let fits = |start: u32, size: u32, all: u32| {
            size > 0 && u64::from(start) + u64::from(size) <= u64::from(all)
        };
        assert!(
            fits(place.x, width, self.0.width)
                && fits(place.y, height, self.0.height)
                && fits(place.layer, layers, self.layers()),
            "{width} x {height} x {layers} at {place:?} is outside of a texture with \
             {} x {} x {}",
            self.0.width,
            self.0.height,
            self.layers()
        );
    }

    fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Texture for CheckingTexture {
    fn width(&self) -> u32 {
        self.0.width
    }
    fn height(&self) -> u32 {
        self.0.height
    }
    fn layers(&self) -> u32 {
        self.0.layers.unwrap_or(1)
    }
    fn format(&self) -> TextureFormat {
        self.0.format
    }
    fn is_copyable(&self) -> bool {
        true
    }
}

impl Backend for CheckingBackend {
    type Buffer = CheckingBuffer;
    type Texture = CheckingTexture;
    type BindGroupLayout = Rc<[Binding]>;
    type BindGroup = CheckingGroup;
    type Shader = ();
    type Pipeline = CheckingPipeline;
    type ComputePipeline = Rc<[Binding]>;
    type Encoder = ();
    type Pass<'e> = CheckingPass;

    fn capabilities(&self) -> Capabilities {
        Capabilities::PORTABLE
    }

    fn is_same_device(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.room, &other.room)
    }

    fn is_lost(&self) -> bool {
        false
    }

    fn create_buffer(
        &self,
        label: &str,
        usage: BufferUsage,
        size: u64,
    ) -> Result<CheckingBuffer, OutOfMemory> {
        let limits = self.capabilities();
        let max = match usage {
            BufferUsage::Uniform | BufferUsage::Vertex => limits.max_buffer_size,
            BufferUsage::Storage | BufferUsage::Output => limits.max_storage_buffer_size,
        };
        assert!(size > 0 && size <= max, "{label}: buffer of {size} bytes");
        self.take_room()?;
        Ok(CheckingBuffer { usage, size })
    }

    fn write_buffer(&self, buffer: &CheckingBuffer, data: &[u8]) {
        assert!(data.len() as u64 <= buffer.size, "too much for the buffer");
        assert_ne!(buffer.usage, BufferUsage::Output);
    }

    fn create_texture(
        &self,
        descriptor: &TextureDescriptor<'_>,
    ) -> Result<CheckingTexture, OutOfMemory> {
        let limits = self.capabilities();
        let is_valid = |size: u32, max: u32| (1..=max).contains(&size);
        assert!(
            is_valid(descriptor.width, limits.max_texture_size)
                && is_valid(descriptor.height, limits.max_texture_size)
                && is_valid(descriptor.layers.unwrap_or(1), limits.max_texture_layers),
            "{descriptor:?} is not possible"
        );
        self.take_room()?;
        Ok(CheckingTexture(Rc::new(TextureInfo {
            width: descriptor.width,
            height: descriptor.height,
            layers: descriptor.layers,
            format: descriptor.format,
            is_target: descriptor.is_target,
        })))
    }

    fn write_texture(
        &self,
        texture: &CheckingTexture,
        place: Place,
        width: u32,
        height: u32,
        data: &[u8],
    ) {
        texture.check_area(place, width, height, 1);
        let pixels = width as usize * height as usize;
        let size = pixels * texture.0.format.bytes_per_pixel() as usize;
        assert_eq!(data.len(), size, "wrong amount of data for a texture");
    }

    fn create_bind_group_layout(&self, _label: &str, bindings: &[Binding]) -> Rc<[Binding]> {
        bindings.into()
    }

    fn create_bind_group(
        &self,
        label: &str,
        layout: &Rc<[Binding]>,
        resources: &[Resource<'_, Self>],
    ) -> CheckingGroup {
        assert_eq!(layout.len(), resources.len(), "{label}: number of bindings");
        let mut uniform = None;
        let mut textures = Vec::new();
        for (binding, resource) in layout.iter().zip(resources) {
            let is_match = match resource {
                Resource::Uniform(buffer, size) => {
                    uniform = Some((*size, buffer.size));
                    *binding == Binding::Uniform && buffer.usage == BufferUsage::Uniform
                }
                Resource::Storage(buffer) => {
                    let is_output = buffer.usage == BufferUsage::Output;
                    (*binding == Binding::Storage && buffer.usage == BufferUsage::Storage)
                        || (*binding == Binding::Output && is_output)
                }
                Resource::Texture(texture) => {
                    textures.push((*texture).clone());
                    let is_array = texture.0.layers.is_some();
                    (*binding == Binding::Texture && !is_array)
                        || (*binding == Binding::TextureArray && is_array)
                }
            };
            assert!(is_match, "{label}: wrong resource for {binding:?}");
        }
        CheckingGroup {
            layout: layout.clone(),
            uniform,
            textures,
        }
    }

    fn create_shader(&self, _source: &ShaderSource<'_>) {}

    fn create_pipeline(&self, descriptor: &PipelineDescriptor<'_, Self>) -> CheckingPipeline {
        CheckingPipeline {
            layouts: descriptor.layouts.iter().map(|l| (*l).clone()).collect(),
            instance_size: descriptor
                .attributes
                .iter()
                .map(|a| Attribute::size(*a))
                .sum(),
            format: descriptor.target_format,
        }
    }

    fn create_compute_pipeline(
        &self,
        descriptor: &ComputePipelineDescriptor<'_, Self>,
    ) -> Rc<[Binding]> {
        descriptor.layout.clone()
    }

    fn create_encoder(&self) {}

    fn begin_pass(
        &self,
        _encoder: &mut (),
        label: &str,
        target: &CheckingTexture,
        _load: Load,
    ) -> CheckingPass {
        assert!(target.0.is_target, "{label}: not a render target");
        CheckingPass {
            target: target.clone(),
            pipeline: None,
            groups: Vec::new(),
            instance_bytes: 0,
        }
    }

    fn copy_texture(
        &self,
        _encoder: &mut (),
        from: (&CheckingTexture, Place),
        to: (&CheckingTexture, Place),
        size: Extent,
    ) {
        from.0
            .check_area(from.1, size.width, size.height, size.layers);
        to.0.check_area(to.1, size.width, size.height, size.layers);
        assert_eq!(from.0.0.format, to.0.0.format, "copy between formats");
        assert!(!from.0.is_same(to.0), "copy within a texture");
    }

    fn compute(
        &self,
        _encoder: &mut (),
        label: &str,
        pipeline: &Rc<[Binding]>,
        group: &CheckingGroup,
        workgroups: [u32; 2],
    ) {
        assert_eq!(*pipeline, group.layout, "{label}: wrong group");
        // WebGPU allows no more along each axis.
        assert!(
            workgroups.iter().all(|n| *n <= 65_535),
            "{label}: {workgroups:?}"
        );
    }

    fn copy_buffer_to_texture(
        &self,
        _encoder: &mut (),
        (buffer, offset): (&CheckingBuffer, u64),
        row_bytes: u32,
        (texture, place): (&CheckingTexture, Place),
        width: u32,
        height: u32,
    ) {
        texture.check_area(place, width, height, 1);
        assert_eq!(buffer.usage, BufferUsage::Output);
        assert!(offset.is_multiple_of(256) && row_bytes.is_multiple_of(256));
        assert!(width * texture.0.format.bytes_per_pixel() <= row_bytes);
        let end = offset + u64::from(row_bytes) * u64::from(height);
        assert!(end <= buffer.size, "copies what is after the buffer");
    }

    fn submit(&self, _encoder: (), _ends_frame: bool) {}

    fn start_timing(&self) {}

    fn take_gpu_time(&self) -> Option<Duration> {
        None
    }

    fn wait(&self) {}

    fn read_texture(&self, _texture: &CheckingTexture) -> Result<Vec<u8>, BackendError> {
        Err(BackendError("this backend draws nothing".into()))
    }
}

impl RenderPass<CheckingBackend> for CheckingPass {
    fn set_pipeline(&mut self, pipeline: &CheckingPipeline) {
        let format = self.target.0.format;
        assert_eq!(pipeline.format, format, "pipeline for another format");
        self.pipeline = Some((pipeline.layouts.clone(), pipeline.instance_size));
    }

    fn set_bind_group(&mut self, index: u32, group: &CheckingGroup, offset: u32) {
        if let Some((visible, size)) = group.uniform {
            let alignment = Capabilities::PORTABLE.uniform_alignment;
            assert!(offset.is_multiple_of(alignment), "offset {offset}");
            assert!(u64::from(offset) + visible <= size, "offset {offset}");
        }
        let index = index as usize;
        if self.groups.len() <= index {
            self.groups.resize(index + 1, None);
        }
        self.groups[index] = Some(group.clone());
    }

    fn set_instance_buffer(&mut self, buffer: &CheckingBuffer) {
        assert_eq!(buffer.usage, BufferUsage::Vertex);
        self.instance_bytes = buffer.size;
    }

    fn set_viewport(&mut self, width: u32, height: u32) {
        let place = Place::default();
        self.target.check_area(place, width, height, 1);
    }

    fn draw(&mut self, _vertices: u32, instances: Range<u32>) {
        let (layouts, instance_size) = self.pipeline.as_ref().expect("no pipeline");
        for (index, layout) in layouts.iter().enumerate() {
            let group = self.groups.get(index).and_then(Option::as_ref);
            let group = group.expect("a group is missing");
            assert_eq!(group.layout, *layout, "wrong group {index}");
            for texture in &group.textures {
                assert!(!texture.is_same(&self.target), "reads its own target");
            }
        }
        let end = u64::from(instances.end) * instance_size;
        assert!(end <= self.instance_bytes, "instances after the buffer");
    }
}
