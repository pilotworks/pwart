use std::{
    fmt,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::WgpuBackend;

/// Convenience bundle for hosts that do not already own a device.
pub struct WgpuContext {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    is_lost: Arc<AtomicBool>,
}

impl WgpuContext {
    /// Pass the window surface, if any, so the adapter is able to present to it.
    pub async fn new(
        instance: &wgpu::Instance,
        compatible_surface: Option<&wgpu::Surface<'_>>,
    ) -> Result<Self, ContextError> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface,
                ..Default::default()
            })
            .await
            .map_err(ContextError::NoAdapter)?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("pwart device"),
                // Only for measurements, so it may be missing.
                required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
                ..Default::default()
            })
            .await
            .map_err(ContextError::NoDevice)?;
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

    /// Blocking constructor without a window, for tests and image export.
    ///
    /// Every call makes a device of its own, but all of them share one instance. The Vulkan
    /// loader of Linux can crash while several threads create and drop instances.
    pub fn headless() -> Result<Self, ContextError> {
        static INSTANCE: OnceLock<wgpu::Instance> = OnceLock::new();
        let instance = INSTANCE.get_or_init(|| {
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle())
        });
        pollster::block_on(Self::new(instance, None))
    }

    /// Unlike `WgpuBackend::new`, this one notices when the device is lost.
    pub fn backend(&self) -> WgpuBackend {
        let is_lost = self.is_lost.clone();
        let check = Arc::new(move || is_lost.load(Ordering::Relaxed));
        WgpuBackend::with_loss_check(self.device.clone(), self.queue.clone(), check)
    }
}

/// Why there is no GPU to draw with.
#[derive(Debug)]
#[non_exhaustive]
pub enum ContextError {
    NoAdapter(wgpu::RequestAdapterError),
    NoDevice(wgpu::RequestDeviceError),
}

impl fmt::Display for ContextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAdapter(e) => write!(f, "no usable GPU adapter: {e}"),
            Self::NoDevice(e) => write!(f, "could not create the GPU device: {e}"),
        }
    }
}

impl std::error::Error for ContextError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoAdapter(e) => Some(e),
            Self::NoDevice(e) => Some(e),
        }
    }
}
