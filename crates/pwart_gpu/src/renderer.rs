use pwart_core::{Color, Picture, Rect};

use crate::{
    Error,
    plan::{Caches, Plan},
    shape::ShapePipeline,
};

pub struct RendererOptions {
    pub target_format: wgpu::TextureFormat,
}

/// What the last frame cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    pub draw_calls: usize,
    /// Commands left after dropping the invisible ones.
    pub instances: usize,
    /// Masks of paths and glyphs that were not in the cache.
    pub masks_rasterized: usize,
}

/// Owns every pipeline. All of them are created up front, never during a frame.
pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    shape: ShapePipeline,
    plan: Plan,
    caches: Caches,
    /// Off only in tests, to compare against drawing one command at a time.
    merge_batches: bool,
}

impl Renderer {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        options: RendererOptions,
    ) -> Result<Self, Error> {
        let format = options.target_format;
        if format != format.remove_srgb_suffix() {
            return Err(Error::SrgbTarget(format));
        }
        let limits = device.limits();
        Ok(Self {
            device: device.clone(),
            queue: queue.clone(),
            shape: ShapePipeline::new(device, format),
            plan: Plan::default(),
            caches: Caches::new(
                limits.max_texture_dimension_2d,
                limits.max_texture_array_layers,
            ),
            merge_batches: true,
        })
    }

    /// Draws `picture` and submits the work. Does not wait for the GPU.
    ///
    /// `clear: None` keeps the previous content of the target. Nothing is drawn
    /// when an error is returned.
    pub fn render(
        &mut self,
        picture: &Picture,
        target: &wgpu::TextureView,
        clear: Option<Color>,
    ) -> Result<(), Error> {
        let size = target.texture().size();
        let viewport = [size.width as f32, size.height as f32];
        let bounds = Rect::from_ltrb(0.0, 0.0, viewport[0], viewport[1]);
        self.caches.begin_frame();
        self.plan
            .build(picture, bounds, &mut self.caches, self.merge_batches)?;
        self.shape.upload(
            &self.device,
            &self.queue,
            &self.plan,
            &mut self.caches,
            viewport,
        )?;

        let load = match clear {
            Some(color) => {
                let [r, g, b, a] = color.premultiplied().map(f64::from);
                wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a })
            }
            None => wgpu::LoadOp::Load,
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            self.shape.draw(&mut pass, &self.plan);
        }
        self.queue.submit([encoder.finish()]);
        // Do not keep images alive until the next frame.
        self.plan.images.clear();
        Ok(())
    }

    pub fn stats(&self) -> FrameStats {
        FrameStats {
            draw_calls: self.plan.batches.len(),
            instances: self.plan.instances.len(),
            masks_rasterized: self.caches.masks.slots.misses,
        }
    }
}

#[cfg(test)]
mod tests {
    use pwart_core::{AlphaType, Canvas, Image, Paint, Shader};
    use pwart_testing::{Tolerance, assert_images_match, random_picture};

    use super::*;
    use crate::{GpuContext, Offscreen};

    #[test]
    fn batching_does_not_change_a_single_pixel() {
        let gpu = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
        let target = Offscreen::new(&gpu.device, 200, 150).unwrap();
        let mut saved_draw_calls = 0;
        for seed in 0..100 {
            let picture = random_picture(seed, 200.0, 150.0, 80);
            let mut draw = |merge| {
                renderer.merge_batches = merge;
                renderer
                    .render(&picture, target.view(), Some(Color::WHITE))
                    .unwrap();
                let image = target.read(&gpu.device, &gpu.queue).unwrap();
                (image, renderer.stats())
            };
            let (separate, separate_stats) = draw(false);
            let (merged, merged_stats) = draw(true);
            assert_eq!(separate_stats.draw_calls, separate_stats.instances);
            assert_eq!(separate_stats.instances, merged_stats.instances);
            saved_draw_calls += separate_stats.draw_calls - merged_stats.draw_calls;
            let name = format!("batching-seed-{seed}");
            assert_images_match(&name, &separate, &merged, Tolerance::EXACT);
        }
        assert!(saved_draw_calls > 0, "nothing was ever merged");
    }

    #[test]
    fn textures_live_as_long_as_their_image() {
        let gpu = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
        let target = Offscreen::new(&gpu.device, 8, 8).unwrap();
        let area = Rect::from_ltrb(0.0, 0.0, 8.0, 8.0);

        let image = Image::from_rgba8(300, 1, vec![255; 1200], AlphaType::Premultiplied).unwrap();
        let mut canvas = Canvas::new(area);
        canvas.draw_rect(area, &Paint::new(Shader::image(image)));
        let picture = canvas.finish();
        for _ in 0..2 {
            renderer.render(&picture, target.view(), None).unwrap();
            assert_eq!(renderer.shape.cached_images(), 1);
        }
        drop(picture);
        let empty = Canvas::new(area).finish();
        renderer.render(&empty, target.view(), None).unwrap();
        assert_eq!(renderer.shape.cached_images(), 0);
    }
}
