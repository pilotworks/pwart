use bytemuck::{Pod, Zeroable, cast_slice};
use pwart_core::FillRule;
use pwart_hal::{
    Backend, Binding, BufferUsage, ComputePipelineDescriptor, OutOfMemory, Place, Resource,
    ShaderSource,
};
use pwart_raster::{TILE_SIZE, TiledPath};

use crate::{Error, buffer::GrowBuffer, recorder::Recorder};

/// Masks are not wider than this. Every row of the output has room for as much.
pub(crate) const MAX_WIDTH: u32 = 1024;

/// Numbers from one row of pixels to the next, with four pixels each. Must match
/// `coverage.wgsl`.
const ROW_STRIDE: u32 = MAX_WIDTH / 4;

/// Workgroups along x. The same.
const GROUPS_PER_ROW: usize = 256;

/// Tiles that only fill up the last row of workgroups.
const NONE: u32 = u32::MAX;

const EVEN_ODD_BIT: u32 = 1 << 31;

/// Mirrors `coverage.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct GpuTile {
    first: u32,
    count: u32,
    winding: i32,
    target_index: u32,
}

/// A mask to compute, and where it goes.
pub(crate) struct Job {
    pub path: TiledPath,
    pub place: Place,
    pub width: u32,
    pub height: u32,
}

/// Rows of pixels that a mask takes up in the output: whole tiles.
pub(crate) fn output_rows(height: u32) -> u32 {
    height.next_multiple_of(TILE_SIZE)
}

/// Computes masks on the GPU.
pub(crate) struct CoveragePipeline<B: Backend> {
    pipeline: B::ComputePipeline,
    layout: B::BindGroupLayout,
    tiles: GrowBuffer<B>,
    edges: GrowBuffer<B>,
    output: GrowBuffer<B>,
    bind_group: B::BindGroup,
}

impl<B: Backend> CoveragePipeline<B> {
    pub fn new(gpu: &B) -> Result<Self, OutOfMemory> {
        let bindings = [Binding::Storage, Binding::Storage, Binding::Output];
        let layout = gpu.create_bind_group_layout("coverage", &bindings);
        let shader = gpu.create_shader(&ShaderSource {
            label: "coverage",
            wgsl: include_str!("shaders/coverage.wgsl"),
        });
        let pipeline = gpu.create_compute_pipeline(&ComputePipelineDescriptor {
            label: "coverage",
            shader: &shader,
            entry: "cs_coverage",
            layout: &layout,
        });
        let tiles = GrowBuffer::new(gpu, "path tiles", BufferUsage::Storage)?;
        let edges = GrowBuffer::new(gpu, "path edges", BufferUsage::Storage)?;
        let output = GrowBuffer::new(gpu, "path coverages", BufferUsage::Output)?;
        Ok(Self {
            bind_group: bind_group(gpu, &layout, [&tiles, &edges, &output]),
            pipeline,
            layout,
            tiles,
            edges,
            output,
        })
    }

    pub fn free_memory(&mut self, gpu: &B) {
        let buffers = [&mut self.tiles, &mut self.edges, &mut self.output];
        for buffer in buffers {
            buffer.shrink(gpu);
        }
        let buffers = [&self.tiles, &self.edges, &self.output];
        self.bind_group = bind_group(gpu, &self.layout, buffers);
    }

    /// Computes all masks and puts them into the atlas. Returns the number of bytes sent
    /// to the GPU.
    pub fn run(&mut self, gpu: &B, jobs: &[Job], atlas: &B::Texture) -> Result<u64, Error> {
        if jobs.is_empty() {
            return Ok(0);
        }
        let mut tiles = Vec::new();
        let mut edges: Vec<[f32; 4]> = Vec::new();
        let mut rows = 0;
        for job in jobs {
            let first_edge = edges.len() as u32;
            let rule = match job.path.rule {
                FillRule::NonZero => 0,
                FillRule::EvenOdd => EVEN_ODD_BIT,
            };
            for (index, tile) in (0..).zip(&job.path.tiles) {
                let (column, row) = (index % job.path.columns, index / job.path.columns);
                tiles.push(GpuTile {
                    first: first_edge + tile.first,
                    count: tile.count | rule,
                    winding: tile.winding,
                    target_index: (rows + row * TILE_SIZE) * ROW_STRIDE + column * TILE_SIZE / 4,
                });
            }
            edges.extend(&job.path.edges);
            rows += output_rows(job.height);
        }
        let empty = GpuTile {
            target_index: NONE,
            ..GpuTile::zeroed()
        };
        tiles.resize(tiles.len().next_multiple_of(GROUPS_PER_ROW), empty);

        let (tile_bytes, edge_bytes): (&[u8], &[u8]) = (cast_slice(&tiles), cast_slice(&edges));
        let output_bytes = rows as usize * MAX_WIDTH as usize;
        let results = [
            self.tiles.reserve(gpu, tile_bytes.len()),
            self.edges.reserve(gpu, edge_bytes.len()),
            self.output.reserve(gpu, output_bytes),
        ];
        // Even after an error, so the group never points at old buffers.
        if results.iter().any(|result| matches!(result, Ok(true))) {
            let buffers = [&self.tiles, &self.edges, &self.output];
            self.bind_group = bind_group(gpu, &self.layout, buffers);
        }
        for result in results {
            result?;
        }
        self.tiles.write(gpu, tile_bytes);
        self.edges.write(gpu, edge_bytes);

        let mut recorder = Recorder::new(gpu, 0);
        let groups = [GROUPS_PER_ROW as u32, (tiles.len() / GROUPS_PER_ROW) as u32];
        recorder.compute("coverage", &self.pipeline, &self.bind_group, groups);
        let mut row = 0;
        for job in jobs {
            let offset = u64::from(row) * u64::from(MAX_WIDTH);
            let from = (self.output.buffer(), offset);
            recorder.copy_buffer(from, MAX_WIDTH, (atlas, job.place), job.width, job.height);
            row += output_rows(job.height);
        }
        recorder.submit(false);
        Ok((tile_bytes.len() + edge_bytes.len()) as u64)
    }
}

fn bind_group<B: Backend>(
    gpu: &B,
    layout: &B::BindGroupLayout,
    buffers: [&GrowBuffer<B>; 3],
) -> B::BindGroup {
    let resources = buffers.map(|buffer| Resource::Storage(buffer.buffer()));
    gpu.create_bind_group("coverage", layout, &resources)
}
