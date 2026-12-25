use pwart_hal::{Backend, Extent, Load, Place};

/// Records the commands of a frame, and counts its passes.
pub(crate) struct Recorder<B: Backend> {
    gpu: B,
    encoder: B::Encoder,
    /// In the whole frame, which may consist of several submissions.
    pub passes: usize,
}

impl<B: Backend> Recorder<B> {
    /// `passes` is the number of passes in this frame so far.
    pub fn new(gpu: &B, passes: usize) -> Self {
        Self {
            gpu: gpu.clone(),
            encoder: gpu.create_encoder(),
            passes,
        }
    }

    pub fn begin_pass(&mut self, label: &str, target: &B::Texture, load: Load) -> B::Pass<'_> {
        self.passes += 1;
        self.gpu.begin_pass(&mut self.encoder, label, target, load)
    }

    pub fn copy_texture(
        &mut self,
        from: (&B::Texture, Place),
        to: (&B::Texture, Place),
        size: Extent,
    ) {
        self.gpu.copy_texture(&mut self.encoder, from, to, size);
    }

    pub fn compute(
        &mut self,
        label: &str,
        pipeline: &B::ComputePipeline,
        group: &B::BindGroup,
        workgroups: [u32; 2],
    ) {
        let encoder = &mut self.encoder;
        self.gpu
            .compute(encoder, label, pipeline, group, workgroups);
    }

    pub fn copy_buffer(
        &mut self,
        from: (&B::Buffer, u64),
        row_bytes: u32,
        to: (&B::Texture, Place),
        width: u32,
        height: u32,
    ) {
        let encoder = &mut self.encoder;
        self.gpu
            .copy_buffer_to_texture(encoder, from, row_bytes, to, width, height);
    }

    pub fn submit(self, ends_frame: bool) {
        self.gpu.submit(self.encoder, ends_frame);
    }
}
