use crate::Error;

/// Convenience bundle for hosts that do not already own a device.
pub struct GpuContext {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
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
                ..Default::default()
            })
            .await
            .map_err(Error::NoDevice)?;
        Ok(Self {
            adapter,
            device,
            queue,
        })
    }

    /// Blocking constructor without a window, for tests and image export.
    pub fn headless() -> Result<Self, Error> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        pollster::block_on(Self::new(&instance, None))
    }
}
