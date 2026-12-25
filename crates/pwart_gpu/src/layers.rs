use pwart_hal::{Backend, OutOfMemory, Texture, TextureDescriptor, TextureFormat};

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
pub(crate) struct LayerPool<B: Backend> {
    textures: Vec<LayerTexture<B>>,
    frame: u64,
    /// The planner makes sure that no more than this is in use at any time. But a frame
    /// with layers of very many different sizes would leave behind as many textures
    /// that fit nothing else.
    pub max_bytes: u64,
}

pub(crate) struct LayerTexture<B: Backend> {
    pub texture: B::Texture,
    /// For reading it as an image.
    pub bind_group: B::BindGroup,
    is_free: bool,
    last_used: u64,
}

impl<B: Backend> LayerTexture<B> {
    fn bytes(&self) -> u64 {
        texture_bytes(
            self.texture.format(),
            self.texture.width(),
            self.texture.height(),
        )
    }
}

fn texture_bytes(format: TextureFormat, width: u32, height: u32) -> u64 {
    u64::from(width) * u64::from(height) * u64::from(format.bytes_per_pixel())
}

impl<B: Backend> LayerPool<B> {
    pub fn new() -> Self {
        Self {
            textures: Vec::new(),
            frame: 0,
            max_bytes: DEFAULT_LAYER_BYTES,
        }
    }

    /// Index of a texture with the given format and undefined content. It belongs to
    /// the caller until `release`, and may be larger than asked for.
    pub fn acquire(
        &mut self,
        gpu: &B,
        image_layout: &B::BindGroupLayout,
        format: TextureFormat,
        (width, height): (u32, u32),
    ) -> Result<usize, OutOfMemory> {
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
        let index = if let Some(index) = free {
            index
        } else {
            let max = gpu.capabilities().max_texture_size;
            let round = |v: u32| {
                if is_scarce {
                    v.next_power_of_two().min(max)
                } else {
                    v
                }
            };
            let (width, height) = (round(width), round(height));
            let texture = create_target(gpu, "layer", format, width, height)?;
            self.textures.push(LayerTexture {
                bind_group: create_texture_bind_group(gpu, image_layout, &texture),
                texture,
                is_free: true,
                last_used: 0,
            });
            self.textures.len() - 1
        };
        self.textures[index].is_free = false;
        self.textures[index].last_used = self.frame;
        Ok(index)
    }

    pub fn get(&self, index: usize) -> &LayerTexture<B> {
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

    /// Gives back the memory. Invalidates all indices.
    pub fn clear(&mut self) {
        self.textures.clear();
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
pub(crate) struct Backdrop<B: Backend> {
    pub texture: B::Texture,
    pub bind_group: B::BindGroup,
}

impl<B: Backend> Backdrop<B> {
    pub fn new(
        gpu: &B,
        image_layout: &B::BindGroupLayout,
        format: TextureFormat,
    ) -> Result<Self, OutOfMemory> {
        // Something to bind until it is needed.
        let texture = create_target(gpu, "backdrop", format, 1, 1)?;
        Ok(Self {
            bind_group: create_texture_bind_group(gpu, image_layout, &texture),
            texture,
        })
    }

    /// Makes room for targets of the given size.
    pub fn reserve(
        &mut self,
        gpu: &B,
        image_layout: &B::BindGroupLayout,
        width: u32,
        height: u32,
    ) -> Result<(), OutOfMemory> {
        let (old_width, old_height) = (self.texture.width(), self.texture.height());
        if old_width >= width && old_height >= height {
            return Ok(());
        }
        let (width, height) = (width.max(old_width), height.max(old_height));
        self.texture = create_target(gpu, "backdrop", self.texture.format(), width, height)?;
        self.bind_group = create_texture_bind_group(gpu, image_layout, &self.texture);
        Ok(())
    }
}

pub(crate) fn create_target<B: Backend>(
    gpu: &B,
    label: &str,
    format: TextureFormat,
    width: u32,
    height: u32,
) -> Result<B::Texture, OutOfMemory> {
    gpu.create_texture(&TextureDescriptor {
        label,
        width,
        height,
        layers: None,
        format,
        is_target: true,
    })
}
