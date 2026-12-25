use std::{
    sync::mpsc::{Receiver, channel},
    time::Duration,
};

const MAX_QUERIES: u32 = wgpu::QUERY_SET_MAX_QUERIES;
const QUERY_SIZE: u64 = wgpu::QUERY_SIZE as u64;

/// Reads the clock of the GPU at both ends of every pass. Never waits: results
/// arrive some time later.
pub(crate) struct GpuTimer {
    queries: wgpu::QuerySet,
    /// Queries of the current frame so far.
    used: u32,
    /// Set between the end of a frame and `read_later`.
    resolved_queries: u32,
    resolved: wgpu::Buffer,
    readback: wgpu::Buffer,
    nanoseconds_per_tick: f32,
    pending: Option<Pending>,
}

struct Pending {
    queries: u32,
    is_mapped: Receiver<bool>,
}

/// Places for the times of the next pass, if there are any left.
pub(crate) fn times_of_pass(
    (queries, used): &mut (wgpu::QuerySet, u32),
) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
    let first = *used;
    if first + 1 >= MAX_QUERIES {
        return None;
    }
    *used += 2;
    Some(wgpu::RenderPassTimestampWrites {
        query_set: queries,
        beginning_of_pass_write_index: Some(first),
        end_of_pass_write_index: Some(first + 1),
    })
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
            used: 0,
            resolved_queries: 0,
            resolved: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            readback: buffer(wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ),
            nanoseconds_per_tick: queue.get_timestamp_period(),
            pending: None,
        })
    }

    /// Where to note times, and the next free place. `None` while an earlier frame is
    /// still being read.
    pub fn queries(&self) -> Option<(wgpu::QuerySet, u32)> {
        let is_free = self.pending.is_none();
        is_free.then(|| (self.queries.clone(), self.used))
    }

    /// `used` is the next free place after the recorded passes.
    pub fn before_submit(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        used: u32,
        ends_frame: bool,
    ) {
        self.used = used;
        if !ends_frame {
            return;
        }
        self.used = 0;
        self.resolved_queries = used;
        if used > 0 {
            encoder.resolve_query_set(&self.queries, 0..used, &self.resolved, 0);
            let size = u64::from(used) * QUERY_SIZE;
            encoder.copy_buffer_to_buffer(&self.resolved, 0, &self.readback, 0, size);
        }
    }

    /// Call after the last commands of a frame were submitted.
    pub fn read_later(&mut self) {
        let queries = std::mem::take(&mut self.resolved_queries);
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
