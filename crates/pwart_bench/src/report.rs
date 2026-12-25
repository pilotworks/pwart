use std::time::Duration;

use pwart::gpu::{FrameStats, FrameTimes};

/// What one frame cost.
pub struct Measured {
    pub times: FrameTimes,
    pub gpu: Option<Duration>,
    pub stats: FrameStats,
}

#[derive(Default)]
pub struct Report {
    frames: Vec<Measured>,
}

impl Report {
    pub const HEADER: &str = "\
| Picture | plan | upload | encode | CPU, worst | GPU | GPU, worst | draws | passes | instances | KB sent |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|";

    pub fn add(&mut self, frame: Measured) {
        self.frames.push(frame);
    }

    pub fn row(&self, name: &str) -> String {
        let of = |value: fn(&Measured) -> Duration| Series::new(self.frames.iter().map(value));
        let plan = of(|f| f.times.plan).median();
        let upload = of(|f| f.times.upload).median();
        let encode = of(|f| f.times.encode).median();
        let cpu = of(|f| f.times.plan + f.times.upload + f.times.encode).worst();
        let gpu = Series::new(self.frames.iter().filter_map(|f| f.gpu));
        let Some(stats) = self.frames.last().map(|f| f.stats) else {
            return format!("| {name} | no frames |");
        };
        format!(
            "| {name} | {plan:.2} | {upload:.2} | {encode:.2} | {cpu:.2} | {:.2} | {:.2} | {} | {} | {} | {} |",
            gpu.median(),
            gpu.worst(),
            stats.draw_calls,
            stats.passes,
            stats.instances,
            stats.uploaded_bytes / 1024,
        )
    }
}

/// Sorted times in milliseconds.
struct Series(Vec<f64>);

impl Series {
    fn new(times: impl Iterator<Item = Duration>) -> Self {
        let mut times: Vec<f64> = times.map(|t| t.as_secs_f64() * 1e3).collect();
        times.sort_by(f64::total_cmp);
        Self(times)
    }

    fn median(&self) -> f64 {
        self.0.get(self.0.len() / 2).copied().unwrap_or(f64::NAN)
    }

    fn worst(&self) -> f64 {
        self.0.last().copied().unwrap_or(f64::NAN)
    }
}
