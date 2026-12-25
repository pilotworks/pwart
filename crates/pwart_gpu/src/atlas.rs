use std::hash::Hash;

use pwart_hal::{Backend, Extent, OutOfMemory, Place, Texture, TextureDescriptor, TextureFormat};

use crate::{
    compute::Job,
    recorder::Recorder,
    slots::{Content, SlotCache},
};

/// Texture array holding the pages of a `SlotCache`.
pub(crate) struct Atlas<B: Backend> {
    label: &'static str,
    texture: B::Texture,
    /// Something to bind while there is nothing in the atlas.
    placeholder: B::Texture,
    generation: u64,
}

impl<B: Backend> Atlas<B> {
    pub fn new(gpu: &B, label: &'static str, format: TextureFormat) -> Result<Self, OutOfMemory> {
        let placeholder = create_texture(gpu, label, format, 1, 1)?;
        Ok(Self {
            label,
            texture: placeholder.clone(),
            placeholder,
            generation: 0,
        })
    }

    /// Gives back the memory. The slots have to be reset as well. Invalidates every bind
    /// group.
    pub fn clear(&mut self) {
        self.texture = self.placeholder.clone();
    }

    pub fn texture(&self) -> &B::Texture {
        &self.texture
    }

    /// Brings the texture up to date. Returns true when it was replaced, which
    /// invalidates every bind group using it.
    ///
    /// Also returns the masks that still have to be computed.
    pub fn sync<K: Eq + Hash>(
        &mut self,
        gpu: &B,
        slots: &mut SlotCache<K>,
    ) -> Result<(bool, Vec<Job>), OutOfMemory> {
        let (size, pages) = (slots.page_size(), slots.page_count());
        if pages == 0 {
            return Ok((false, Vec::new()));
        }
        let is_current = self.generation == slots.generation;
        let (old_size, old_pages) = (self.texture.width(), self.texture.layers());
        let is_right_size = if is_current {
            old_size >= size && old_pages >= pages
        } else {
            // Nothing to keep, so take the chance to shrink.
            old_size == size && old_pages == pages
        };
        if !is_right_size {
            let texture = create_texture(gpu, self.label, self.texture.format(), size, pages)?;
            if is_current {
                let mut recorder = Recorder::new(gpu, 0);
                let everything = Extent {
                    width: old_size,
                    height: old_size,
                    layers: old_pages,
                };
                let corner = Place::default();
                recorder.copy_texture((&self.texture, corner), (&texture, corner), everything);
                // Must run before the uploads below.
                recorder.submit(false);
            }
            self.texture = texture;
        }
        self.generation = slots.generation;

        let mut jobs = Vec::new();
        for upload in slots.uploads.drain(..) {
            let place = Place {
                x: upload.slot.x,
                y: upload.slot.y,
                layer: upload.slot.page,
            };
            let (width, height) = (upload.width, upload.height);
            match upload.content {
                Content::Pixels(data) => {
                    gpu.write_texture(&self.texture, place, width, height, &data);
                }
                Content::Path(path) => jobs.push(Job {
                    path,
                    place,
                    width,
                    height,
                }),
            }
        }
        Ok((!is_right_size, jobs))
    }
}

fn create_texture<B: Backend>(
    gpu: &B,
    label: &str,
    format: TextureFormat,
    size: u32,
    pages: u32,
) -> Result<B::Texture, OutOfMemory> {
    gpu.create_texture(&TextureDescriptor {
        label,
        width: size,
        height: size,
        layers: Some(pages),
        format,
        is_target: false,
    })
}
