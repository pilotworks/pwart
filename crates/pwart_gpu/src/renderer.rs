use pwart_core::{Color, Picture, Rect};

use crate::{
    Error,
    plan::{Caches, Plan},
    shape::{ShapePipeline, Target},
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
    /// More than one if there are layers, filters, or blend modes that read the
    /// backdrop.
    pub passes: usize,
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
    /// Off only in tests, to act as if no target could be copied.
    allow_target_copies: bool,
    passes: usize,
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
            allow_target_copies: true,
            passes: 0,
        })
    }

    /// Draws `picture` and submits the work. Does not wait for the GPU.
    ///
    /// `clear: None` keeps the previous content of the target. Nothing is drawn
    /// when an error is returned.
    ///
    /// Blend modes such as `Multiply` read what is already there. That is faster
    /// if the texture of the target has the usage `COPY_SRC`. Without it, and
    /// without a clear color, such pictures are an error.
    pub fn render(
        &mut self,
        picture: &Picture,
        target: &wgpu::TextureView,
        clear: Option<Color>,
    ) -> Result<(), Error> {
        let texture = target.texture();
        let size = (texture.width(), texture.height());
        let bounds = Rect::from_ltrb(0.0, 0.0, size.0 as f32, size.1 as f32);
        let is_readable =
            self.allow_target_copies && texture.usage().contains(wgpu::TextureUsages::COPY_SRC);
        self.caches.begin_frame();
        self.plan.build(
            picture,
            bounds,
            &mut self.caches,
            self.merge_batches,
            is_readable,
        )?;
        if self.plan.avoids_reading_target() && clear.is_none() {
            return Err(Error::TargetNotReadable);
        }
        self.shape.upload(
            &self.device,
            &self.queue,
            &self.plan,
            &mut self.caches,
            size,
        )?;

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        let target = Target {
            view: target,
            clear,
        };
        self.passes = self
            .shape
            .encode(&self.device, &mut encoder, &self.plan, &target);
        self.queue.submit([encoder.finish()]);
        // Do not keep images alive until the next frame.
        self.plan.images.clear();
        Ok(())
    }

    pub fn stats(&self) -> FrameStats {
        FrameStats {
            draw_calls: self.plan.batches.len(),
            instances: self.plan.instances.len(),
            passes: self.passes,
            masks_rasterized: self.caches.masks.slots.misses,
        }
    }
}

#[cfg(test)]
mod tests {
    use pwart_core::{Affine, AlphaType, BlendMode, Canvas, Image, LayerPaint, Paint, Shader};
    use pwart_testing::{Tolerance, assert_images_match, random_picture, scenes};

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

    /// Going through a layer must give the same pixels as reading the target.
    #[test]
    fn unreadable_targets_look_the_same() {
        let gpu = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
        let target = Offscreen::new(&gpu.device, scenes::WIDTH, scenes::HEIGHT).unwrap();
        let picture = scenes::find("blend_groups")
            .unwrap()
            .picture(Affine::IDENTITY);
        // Translucent, so the color of the target matters, too.
        let clear = Some(Color::new(0.2, 0.5, 0.9, 0.5));
        let mut draw = |allow| {
            renderer.allow_target_copies = allow;
            renderer.render(&picture, target.view(), clear).unwrap();
            assert_eq!(renderer.plan.avoids_reading_target(), !allow);
            target.read(&gpu.device, &gpu.queue).unwrap()
        };
        let (direct, indirect) = (draw(true), draw(false));
        assert_images_match("unreadable", &direct, &indirect, Tolerance::EXACT);

        let error = renderer.render(&picture, target.view(), None);
        assert!(matches!(error, Err(Error::TargetNotReadable)));
    }

    #[test]
    fn layers_share_textures_and_give_them_back() {
        let gpu = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
        let target = Offscreen::new(&gpu.device, 200, 200).unwrap();
        let area = Rect::from_ltrb(0.0, 0.0, 200.0, 200.0);
        let half = LayerPaint::new().with_alpha(0.5);
        // Ten groups in a row. Each one has a group inside, which is finished
        // before the next one begins.
        let mut canvas = Canvas::new(area);
        for i in 0..10 {
            let rect = Rect::from_xywh(5.0 * i as f32, 10.0, 30.0, 30.0);
            let paint = Paint::fill(Color::BLACK);
            canvas.with_layer(None, &half, |c| {
                c.draw_rect(rect, &paint);
                c.with_layer(None, &half, |c| {
                    c.draw_rect(rect, &paint);
                    c.draw_rect(rect, &paint);
                });
            });
        }
        let picture = canvas.finish();
        for _ in 0..3 {
            renderer.render(&picture, target.view(), None).unwrap();
            // The outer ones are all read by the target. One more for the insides.
            assert_eq!(renderer.shape.layer_textures(), 11);
            assert_eq!(renderer.stats().passes, 21);
        }
        let empty = Canvas::new(area).finish();
        for _ in 0..40 {
            renderer.render(&empty, target.view(), None).unwrap();
        }
        assert_eq!(renderer.shape.layer_textures(), 0);
    }

    #[test]
    fn copies_of_the_target_split_passes() {
        let gpu = GpuContext::headless().unwrap();
        let options = RendererOptions {
            target_format: Offscreen::FORMAT,
        };
        let mut renderer = Renderer::new(&gpu.device, &gpu.queue, options).unwrap();
        let target = Offscreen::new(&gpu.device, 200, 200).unwrap();
        let mut passes = |step: f32, blend| {
            let mut canvas = Canvas::new(Rect::from_ltrb(0.0, 0.0, 200.0, 200.0));
            for i in 0..5 {
                let rect = Rect::from_xywh(step * i as f32, 10.0, 20.0, 20.0);
                canvas.draw_rect(rect, &Paint::fill(Color::BLACK).with_blend(blend));
            }
            renderer
                .render(&canvas.finish(), target.view(), None)
                .unwrap();
            renderer.stats().passes
        };
        assert_eq!(passes(10.0, BlendMode::Plus), 1);
        // Apart from each other, one copy is enough.
        assert_eq!(passes(30.0, BlendMode::Multiply), 2);
        assert_eq!(passes(10.0, BlendMode::Multiply), 6);
    }
}
