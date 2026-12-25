use std::{
    sync::mpsc::{Receiver, channel},
    time::Duration,
};

/// Records the passes of a frame, and optionally how long the GPU takes for them.
pub(crate) struct Recorder {
    pub encoder: wgpu::CommandEncoder,
    /// Where to note the times.
    queries: Option<wgpu::QuerySet>,
    /// In the whole frame, which may consist of several submissions.
    pub passes: usize,
}

impl Recorder {
    /// `passes` is the number of passes in this frame so far.
    pub fn new(device: &wgpu::Device, timer: Option<&GpuTimer>, passes: usize) -> Self {
        Self {
            encoder: device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            }),
            // Unless it is still busy with an earlier frame.
            queries: timer
                .filter(|t| t.pending.is_none())
                .map(|t| t.queries.clone()),
            passes,
        }
    }

    pub fn begin_pass(
        &mut self,
        label: &str,
        view: &wgpu::TextureView,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> wgpu::RenderPass<'_> {
        let first_query = self.passes as u32 * 2;
        self.passes += 1;
        let queries = self.queries.as_ref();
        let queries = queries.filter(|_| first_query + 1 < MAX_QUERIES);
        self.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            timestamp_writes: queries.map(|queries| wgpu::RenderPassTimestampWrites {
                query_set: queries,
                beginning_of_pass_write_index: Some(first_query),
                end_of_pass_write_index: Some(first_query + 1),
            }),
            ..Default::default()
        })
    }
}

const MAX_QUERIES: u32 = wgpu::QUERY_SET_MAX_QUERIES;
const QUERY_SIZE: u64 = wgpu::QUERY_SIZE as u64;

/// Reads the clock of the GPU at both ends of every pass. Never waits: results
/// arrive some time later.
pub(crate) struct GpuTimer {
    queries: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    readback: wgpu::Buffer,
    nanoseconds_per_tick: f32,
    pending: Option<Pending>,
}

struct Pending {
    queries: u32,
    is_mapped: Receiver<bool>,
}

impl GpuTimer {
    /// `None` if the device cannot do it.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("timestamps"),
                size: u64::from(MAX_QUERIES) * QUERY_SIZE,
                usage,
                mapped_at_creation: false,
            })
        };
        Some(Self {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: MAX_QUERIES,
            }),
            resolved: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            readback: buffer(wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ),
            nanoseconds_per_tick: queue.get_timestamp_period(),
            pending: None,
        })
    }

    /// Call after the last pass of a frame, before the commands are submitted. Returns how many
    /// queries to pass to `read_later`.
    pub fn resolve(&self, recorder: &mut Recorder) -> u32 {
        let queries = (recorder.passes as u32 * 2).min(MAX_QUERIES);
        if recorder.queries.is_none() || queries == 0 {
            return 0;
        }
        let encoder = &mut recorder.encoder;
        encoder.resolve_query_set(&self.queries, 0..queries, &self.resolved, 0);
        let size = u64::from(queries) * QUERY_SIZE;
        encoder.copy_buffer_to_buffer(&self.resolved, 0, &self.readback, 0, size);
        queries
    }

    /// Call after the commands were submitted.
    pub fn read_later(&mut self, queries: u32) {
        if queries == 0 {
            return;
        }
        let (sender, is_mapped) = channel();
        let bytes = 0..u64::from(queries) * QUERY_SIZE;
        self.readback
            .map_async(wgpu::MapMode::Read, bytes, move |result| {
                let _ = sender.send(result.is_ok());
            });
        self.pending = Some(Pending { queries, is_mapped });
    }

    /// From the beginning of the first pass to the end of the last, once known.
    pub fn take_result(&mut self) -> Option<Duration> {
        let pending = self.pending.as_ref()?;
        let is_mapped = pending.is_mapped.try_recv().ok()?;
        let bytes = 0..u64::from(pending.queries) * QUERY_SIZE;
        self.pending = None;
        if !is_mapped {
            return None;
        }
        let ticks = self.readback.get_mapped_range(bytes).ok().map(|mapped| {
            let ticks = mapped.as_chunks().0.iter().map(|b| u64::from_le_bytes(*b));
            // Some drivers leave out passes that draw nothing.
            let (first, last) = ticks
                .filter(|t| *t > 0)
                .fold((u64::MAX, 0), |(min, max), t| (min.min(t), max.max(t)));
            last.saturating_sub(first)
        });
        self.readback.unmap();
        let nanoseconds = ticks? as f64 * f64::from(self.nanoseconds_per_tick);
        Some(Duration::from_nanos(nanoseconds as u64))
    }
}
