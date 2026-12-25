/// Axis-aligned rectangle. Y points down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub const fn from_ltrb(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn from_xywh(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self::from_ltrb(x, y, x + width, y + height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xywh_converts_to_edges() {
        assert_eq!(
            Rect::from_xywh(10.0, 20.0, 30.0, 40.0),
            Rect::from_ltrb(10.0, 20.0, 40.0, 60.0)
        );
    }
}
