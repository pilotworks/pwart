use crate::{images::create_texture_bind_group, plan::DEFAULT_LAYER_BYTES};

/// Textures are rounded up to multiples of this, so that layers of similar size
/// can share them.
const SIZE_STEP: u32 = 128;

/// Frames that an unused texture is kept for.
const MAX_IDLE_FRAMES: u64 = 30;

/// Size of the texture for a layer. `max` is the limit of the device.
pub(crate) fn texture_size(width: u32, height: u32, max: u32) -> (u32, u32) {
    let round = |v: u32| v.next_multiple_of(SIZE_STEP).min(max);
    (round(width), round(height))
}

/// Textures that layers are drawn into, and filtered in. Reused within and between
/// frames.
#[derive(Default)]
pub(crate) struct LayerPool {
    textures: Vec<LayerTexture>,
    frame: u64,
    /// The planner makes sure that no more than this is in use at any time. But a frame
    /// with layers of very many different sizes would leave behind as many textures
    /// that fit nothing else.
    pub max_bytes: u64,
}

pub(crate) struct LayerTexture {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    /// For reading it as an image.
    pub bind_group: wgpu::BindGroup,
    is_free: bool,
    last_used: u64,
}

impl LayerTexture {
    fn bytes(&self) -> u64 {
        texture_bytes(
            self.texture.format(),
            self.texture.width(),
            self.texture.height(),
        )
    }
}

fn texture_bytes(format: wgpu::TextureFormat, width: u32, height: u32) -> u64 {
    let pixel = format.block_copy_size(None).unwrap_or(4);
    u64::from(width) * u64::from(height) * u64::from(pixel)
}

impl LayerPool {
    pub fn new() -> Self {
        Self {
            max_bytes: DEFAULT_LAYER_BYTES,
            ..Default::default()
        }
    }

    /// Index of a texture with the given format and undefined content. It belongs to
    /// the caller until `release`, and may be larger than asked for.
    pub fn acquire(
        &mut self,
        device: &wgpu::Device,
        image_layout: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
        (width, height): (u32, u32),
    ) -> usize {
        let free = self.textures.iter().position(|t| {
            let size = (t.texture.width(), t.texture.height());
            t.is_free && t.texture.format() == format && size == (width, height)
        });
        // When memory gets scarce, be less picky, and only make sizes that others can use.
        let total = self.bytes() + texture_bytes(format, width, height);
        let is_scarce = total > self.max_bytes / 2;
        let free = free.or_else(|| {
            let textures = self.textures.iter().enumerate().filter(|_| is_scarce);
            let fitting = textures.filter(|(_, t)| {
                let has_room = t.texture.width() >= width && t.texture.height() >= height;
                t.is_free && t.texture.format() == format && has_room
            });
            let smallest = fitting.min_by_key(|(_, t)| t.bytes());
            smallest.map(|(index, _)| index)
        });
        let index = free.unwrap_or_else(|| {
            let max = device.limits().max_texture_dimension_2d;
            let round = |v: u32| {
                if is_scarce {
                    v.next_power_of_two().min(max)
                } else {
                    v
                }
            };
            let (width, height) = (round(width), round(height));
            let texture = create_target(device, "layer", format, width, height);
            self.textures.push(LayerTexture {
                view: texture.create_view(&Default::default()),
                bind_group: create_texture_bind_group(device, image_layout, &texture),
                texture,
                is_free: true,
                last_used: 0,
            });
            self.textures.len() - 1
        });
        self.textures[index].is_free = false;
        self.textures[index].last_used = self.frame;
        index
    }

    pub fn get(&self, index: usize) -> &LayerTexture {
        &self.textures[index]
    }

    /// Commands recorded so far may still use the texture; commands recorded from
    /// now on may overwrite it.
    pub fn release(&mut self, index: usize) {
        self.textures[index].is_free = true;
    }

    /// Call when nothing is in use anymore. Invalidates all indices.
    pub fn end_frame(&mut self) {
        let frame = self.frame;
        self.textures
            .retain(|t| t.last_used + MAX_IDLE_FRAMES > frame);
        self.frame += 1;
    }

    /// Of all textures, whether they are in use or not.
    pub fn bytes(&self) -> u64 {
        self.textures.iter().map(LayerTexture::bytes).sum()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.textures.len()
    }
}

/// Copy of the part of a target that is about to be blended with. A shader
/// cannot read the texture it is drawing into.
pub(crate) struct Backdrop {
    format: wgpu::TextureFormat,
    pub texture: wgpu::Texture,
    pub bind_group: wgpu::BindGroup,
}

impl Backdrop {
    pub fn new(
        device: &wgpu::Device,
        image_layout: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
    ) -> Self {
        // Something to bind until it is needed.
        let texture = create_target(device, "backdrop", format, 1, 1);
        Self {
            format,
            bind_group: create_texture_bind_group(device, image_layout, &texture),
            texture,
        }
    }

    /// Makes room for targets of the given size.
    pub fn reserve(
        &mut self,
        device: &wgpu::Device,
        image_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
    ) {
        let (old_width, old_height) = (self.texture.width(), self.texture.height());
        if old_width >= width && old_height >= height {
            return;
        }
        let (width, height) = (width.max(old_width), height.max(old_height));
        self.texture = create_target(device, "backdrop", self.format, width, height);
        self.bind_group = create_texture_bind_group(device, image_layout, &self.texture);
    }
}

pub(crate) fn create_target(
    device: &wgpu::Device,
    label: &str,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}
