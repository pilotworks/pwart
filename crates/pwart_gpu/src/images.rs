use std::collections::HashMap;

use pwart_core::{Image, Paint, Shader, WeakImage};
use pwart_raster::{ShrinkFactors, shrunk_paint};

use crate::{
    Error,
    slots::{SlotCache, SlotCacheOptions},
};

/// Images up to this size share an atlas, so they do not split batches. This
/// covers emoji and icons.
const MAX_ATLAS_SIZE: u32 = 256;

pub(crate) fn fits_atlas(image: &Image) -> bool {
    image.width() <= MAX_ATLAS_SIZE && image.height() <= MAX_ATLAS_SIZE
}

/// Slots of small images, by image id.
pub(crate) fn small_image_cache(max_page_size: u32, max_pages: u32) -> SlotCache<u64> {
    SlotCache::new(SlotCacheOptions {
        what: "small images",
        bytes_per_pixel: 4,
        page_size: 1024,
        max_bytes: 64 << 20,
        max_page_size,
        max_pages,
    })
}

/// Smaller copies of images. See `shrunk_paint`.
#[derive(Default)]
pub(crate) struct ShrunkImages {
    entries: HashMap<ShrunkKey, ShrunkEntry>,
    frame: u64,
}

/// Image, source and factors.
type ShrunkKey = (u64, [u32; 4], ShrinkFactors);

struct ShrunkEntry {
    original: WeakImage,
    image: Image,
    last_used: u64,
}

/// Making a copy of a large photo takes long enough to drop a frame, so copies are kept
/// for a while: 10 seconds at 60 frames per second.
const MAX_IDLE_FRAMES: u64 = 600;

impl ShrunkImages {
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        let oldest = self.frame.saturating_sub(MAX_IDLE_FRAMES);
        self.entries
            .retain(|_, e| e.last_used >= oldest && e.original.is_alive());
    }

    /// The paint with a smaller image, which is made if necessary.
    pub fn get(&mut self, paint: &Paint, factors: ShrinkFactors) -> Option<Paint> {
        let Shader::Image {
            image: original,
            source,
            ..
        } = &paint.shader
        else {
            return None;
        };
        let edges = [source.left, source.top, source.right, source.bottom];
        let key = (original.id(), edges.map(|v| v as u32), factors);
        let known = self.entries.get_mut(&key);
        let image = known.map(|entry| {
            entry.last_used = self.frame;
            entry.image.clone()
        });
        let shrunk = shrunk_paint(paint, factors, image)?;
        if let Shader::Image { image, .. } = &shrunk.shader {
            self.entries.entry(key).or_insert_with(|| ShrunkEntry {
                original: original.downgrade(),
                image: image.clone(),
                last_used: self.frame,
            });
        }
        Some(shrunk)
    }
}

/// Textures for larger images, uploaded on first use and kept while the image
/// lives.
pub(crate) struct ImageCache {
    layout: wgpu::BindGroupLayout,
    /// Bound when a batch uses no image.
    placeholder: wgpu::BindGroup,
    entries: HashMap<u64, Entry>,
}

struct Entry {
    image: WeakImage,
    /// Keeps the texture alive.
    bind_group: wgpu::BindGroup,
}

impl ImageCache {
    pub fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    // The shader only uses `textureLoad`.
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let texture = create_texture(device, 1, 1);
        Self {
            placeholder: create_texture_bind_group(device, &layout, &texture),
            layout,
            entries: HashMap::new(),
        }
    }

    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    /// Frees the textures of images that no longer exist.
    pub fn evict_dropped(&mut self) {
        self.entries.retain(|_, entry| entry.image.is_alive());
    }

    /// Uploads the image unless that was done before. Returns the number of bytes.
    pub fn ensure(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: &Image,
    ) -> Result<u64, Error> {
        if self.entries.contains_key(&image.id()) {
            return Ok(0);
        }
        let (width, height) = (image.width(), image.height());
        let max = device.limits().max_texture_dimension_2d;
        if width > max || height > max {
            return Err(Error::InvalidSize { width, height, max });
        }
        let texture = create_texture(device, width, height);
        queue.write_texture(
            texture.as_image_copy(),
            image.pixels().data(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
            texture.size(),
        );
        let entry = Entry {
            image: image.downgrade(),
            bind_group: create_texture_bind_group(device, &self.layout, &texture),
        };
        self.entries.insert(image.id(), entry);
        Ok(image.pixels().data().len() as u64)
    }

    /// The bind group of an image passed to `ensure` before.
    pub fn bind_group(&self, image: Option<&Image>) -> &wgpu::BindGroup {
        image
            .and_then(|image| self.entries.get(&image.id()))
            .map_or(&self.placeholder, |entry| &entry.bind_group)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

fn create_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("image"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

/// Lets the shader read a texture as an image.
pub(crate) fn create_texture_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    texture: &wgpu::Texture,
) -> wgpu::BindGroup {
    let view = texture.create_view(&Default::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("image"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    })
}
