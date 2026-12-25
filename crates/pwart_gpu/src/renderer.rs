use pwart_core::Color;

use crate::{
    DemoScene, Error,
    demo::{RectPipeline, TrianglePipeline},
};

pub struct RendererOptions {
    pub target_format: wgpu::TextureFormat,
}

/// Owns every pipeline. All of them are created up front, never during a frame.
pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    triangle: TrianglePipeline,
    rect: RectPipeline,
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
        Ok(Self {
            device: device.clone(),
            queue: queue.clone(),
            triangle: TrianglePipeline::new(device, format),
            rect: RectPipeline::new(device, format),
        })
    }

    /// Draws one demo scene. M1 replaces `scene` with a `Picture`.
    ///
    /// `clear: None` keeps the previous content of the target.
    pub fn render(&mut self, scene: DemoScene, target: &wgpu::TextureView, clear: Option<Color>) {
        let size = target.texture().size();
        if let DemoScene::Rect { rect, color } = scene {
            let viewport = [size.width as f32, size.height as f32];
            self.rect.upload(&self.queue, rect, color, viewport);
        }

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
            match scene {
                DemoScene::Clear => {}
                DemoScene::Triangle => self.triangle.draw(&mut pass),
                DemoScene::Rect { .. } => self.rect.draw(&mut pass),
            }
        }
        self.queue.submit([encoder.finish()]);
    }
}
