/// Premultiplied RGBA8 pixels in memory, tightly packed, top row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixmap {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl Pixmap {
    /// Transparent pixels.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![0; byte_len(width, height)],
        }
    }

    /// `None` when `data` does not hold exactly `width * height` pixels.
    pub fn from_premultiplied(width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
        // In u128, because huge sizes from untrusted input must not overflow.
        let expected = u128::from(width) * u128::from(height) * 4;
        (data.len() as u128 == expected).then_some(Self {
            width,
            height,
            data,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Four bytes for each pixel, row by row from the top, premultiplied.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Red, green, blue and alpha, row by row from the top, premultiplied.
    pub fn pixels(&self) -> &[[u8; 4]] {
        self.data.as_chunks().0
    }

    /// The same for changing them. Colors must not be larger than alpha.
    pub fn pixels_mut(&mut self) -> &mut [[u8; 4]] {
        self.data.as_chunks_mut().0
    }

    /// Panics when `(x, y)` is out of bounds.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(
            x < self.width && y < self.height,
            "({x}, {y}) out of bounds"
        );
        self.pixels()[y as usize * self.width as usize + x as usize]
    }
}

fn byte_len(width: u32, height: u32) -> usize {
    width as usize * height as usize * 4
}
