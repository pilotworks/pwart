/// Turns input into decisions. Zeros forever after the end, so that every input means
/// something and shorter input means less.
pub struct Bytes<'a> {
    data: &'a [u8],
    /// Leave out large blurs, and transforms that would enlarge them.
    pub has_small_blurs: bool,
    pub has_no_blurs: bool,
    pub has_no_filters: bool,
}

impl<'a> Bytes<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            has_small_blurs: false,
            has_no_blurs: false,
            has_no_filters: false,
        }
    }

    pub fn is_for_reference(&self) -> bool {
        self.has_small_blurs || self.has_no_blurs
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn byte(&mut self) -> u8 {
        let Some((first, rest)) = self.data.split_first() else {
            return 0;
        };
        self.data = rest;
        *first
    }

    pub fn below(&mut self, limit: usize) -> usize {
        usize::from(self.byte()) % limit
    }

    pub fn pick<T: Clone>(&mut self, choices: &[T]) -> T {
        choices[self.below(choices.len())].clone()
    }

    /// Mostly between -60 and 60, but anything is possible.
    pub fn number(&mut self) -> f32 {
        const SPECIAL: [f32; 12] = [
            0.0,
            -0.0,
            1.0,
            0.5,
            1e-30,
            1e-4,
            1e5,
            1e20,
            f32::MAX,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ];
        let byte = self.byte();
        match usize::from(byte) {
            index @ 0..12 => SPECIAL[index],
            12..16 => f32::from_le_bytes([(); 4].map(|()| self.byte())),
            _ => (f32::from(byte) - 136.0) / 2.0 + f32::from(self.byte()) / 256.0,
        }
    }
}
