use std::hash::Hash;

use crate::slots::SlotCache;

/// Texture array holding the pages of a `SlotCache`.
pub(crate) struct Atlas {
    label: &'static str,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    generation: u64,
}

impl Atlas {
    pub fn new(device: &wgpu::Device, label: &'static str, format: wgpu::TextureFormat) -> Self {
        // Something to bind until the first slot is filled.
        let texture = create_texture(device, label, format, 1, 1);
        Self {
            label,
            view: create_view(&texture),
            texture,
            generation: 0,
        }
    }

    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// Brings the texture up to date. Returns true when it was replaced, which
    /// invalidates every bind group using it.
    pub fn sync<K: Copy + Eq + Hash>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slots: &mut SlotCache<K>,
    ) -> bool {
        let (size, pages) = (slots.page_size(), slots.page_count());
        if pages == 0 {
            return false;
        }
        let is_current = self.generation == slots.generation;
        let (old_size, old_pages) = (self.texture.width(), self.texture.depth_or_array_layers());
        let is_right_size = if is_current {
            old_size >= size && old_pages >= pages
        } else {
            // Nothing to keep, so take the chance to shrink.
            old_size == size && old_pages == pages
        };
        if !is_right_size {
            let texture = create_texture(device, self.label, self.texture.format(), size, pages);
            if is_current {
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("grow atlas"),
                });
                encoder.copy_texture_to_texture(
                    self.texture.as_image_copy(),
                    texture.as_image_copy(),
                    self.texture.size(),
                );
                // Must run before the uploads below.
                queue.submit([encoder.finish()]);
            }
            self.view = create_view(&texture);
            self.texture = texture;
        }
        self.generation = slots.generation;

        for upload in slots.uploads.drain(..) {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    origin: wgpu::Origin3d {
                        x: upload.slot.x,
                        y: upload.slot.y,
                        z: upload.slot.page,
                    },
                    ..self.texture.as_image_copy()
                },
                &upload.data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(upload.data.len() as u32 / upload.height),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: upload.width,
                    height: upload.height,
                    depth_or_array_layers: 1,
                },
            );
        }
        !is_right_size
    }
}

fn create_texture(
    device: &wgpu::Device,
    label: &str,
    format: wgpu::TextureFormat,
    size: u32,
    pages: u32,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: pages,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn create_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        // The default for a single layer would not be an array.
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}
