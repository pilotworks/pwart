use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use crate::Error;

/// Convenience bundle for hosts that do not already own a device.
pub struct GpuContext {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    is_lost: Arc<AtomicBool>,
}

impl GpuContext {
    /// Pass the window surface, if any, so the adapter is able to present to it.
    pub async fn new(
        instance: &wgpu::Instance,
        compatible_surface: Option<&wgpu::Surface<'_>>,
    ) -> Result<Self, Error> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface,
                ..Default::default()
            })
            .await
            .map_err(Error::NoAdapter)?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("pwart device"),
                // Only for measurements, so it may be missing.
                required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
                ..Default::default()
            })
            .await
            .map_err(Error::NoDevice)?;
        let is_lost = Arc::new(AtomicBool::new(false));
        let flag = is_lost.clone();
        device.set_device_lost_callback(move |_, _| flag.store(true, Ordering::Relaxed));
        Ok(Self {
            adapter,
            device,
            queue,
            is_lost,
        })
    }

    /// True when the GPU stopped working for us, for example after a driver update or a
    /// crash. Everything on it is gone.
    ///
    /// Make a new context and a new `Renderer`. Pictures, images and fonts stay valid,
    /// because they never depend on the GPU, and so do tile caches.
    pub fn is_lost(&self) -> bool {
        self.is_lost.load(Ordering::Relaxed)
    }

    /// Blocking constructor without a window, for tests and image export.
    pub fn headless() -> Result<Self, Error> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        pollster::block_on(Self::new(&instance, None))
    }
}
