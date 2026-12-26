use std::{
    fmt,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::{Affine, Color, Image, Path, PathElement, Picture, Point};

/// Where the shapes of glyphs come from. Implemented by `pwart_text` for font
/// files; hosts can implement it for their own glyphs, such as icons.
///
/// All functions use em units: the font size is 1, the origin is on the
/// baseline, and y points down.
///
/// Return the same `Path` and `Image` again for the same glyph. Renderers find
/// their cached copies by id.
pub trait GlyphSource: Send + Sync {
    /// `None` when the glyph has no outline, as for spaces.
    fn outline(&self, glyph: u32) -> Option<Path>;

    /// Drawing in several colors to use instead of anything else. `foreground` is the color
    /// of the text, and always opaque.
    ///
    /// This is copied into the picture while text is being recorded.
    fn picture(&self, _glyph: u32, _foreground: Color) -> Option<Picture> {
        None
    }

    /// Color image to use instead of the outline, as for emoji.
    ///
    /// `size` is the font size in device pixels. The image should have close to
    /// that resolution, or renderers have to shrink it again for every size.
    fn image(&self, glyph: u32, size: f32) -> Option<GlyphImage>;
}

/// A glyph in the form of pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphImage {
    pub image: Image,
    /// Maps image pixels to em units.
    pub transform: Affine,
}

/// Handle to the glyphs of a font. Cloning is cheap.
///
/// Two fonts are equal only if one is a clone of the other.
#[derive(Clone)]
pub struct Font {
    inner: Arc<Inner>,
}

struct Inner {
    id: u64,
    source: Box<dyn GlyphSource>,
}

impl Font {
    /// Every call makes a different font, even with the same source.
    pub fn new(source: impl GlyphSource + 'static) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Self {
            inner: Arc::new(Inner {
                id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
                source: Box::new(source),
            }),
        }
    }

    /// Unique for the lifetime of the process, shared by clones.
    pub fn id(&self) -> u64 {
        self.inner.id
    }

    /// See [`GlyphSource::outline`].
    pub fn outline(&self, glyph: u32) -> Option<Path> {
        self.inner.source.outline(glyph)
    }

    /// See [`GlyphSource::picture`].
    pub fn picture(&self, glyph: u32, foreground: Color) -> Option<Picture> {
        self.inner.source.picture(glyph, foreground)
    }

    /// See [`GlyphSource::image`].
    pub fn image(&self, glyph: u32, size: f32) -> Option<GlyphImage> {
        self.inner.source.image(glyph, size)
    }
}

impl PartialEq for Font {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl fmt::Debug for Font {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Font#{}", self.id())
    }
}

/// One glyph of a [`GlyphRun`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionedGlyph {
    /// Its number in the font. Not a character.
    pub id: u32,
    /// From the origin of the run to the origin of the glyph.
    pub offset: Point,
}

/// Glyphs of one font at one size, already laid out.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphRun {
    pub font: Font,
    /// Font size in local units.
    pub size: f32,
    pub glyphs: Arc<[PositionedGlyph]>,
}

/// Straight lines that stand for one curve when looking for where it crosses a band. The
/// largest error is about a thousandth of the font size.
const CURVE_STEPS: u8 = 16;

impl GlyphRun {
    /// Where the glyphs cross a horizontal band, as ranges of x from left to right that do
    /// not overlap. An underline leaves these out, and a little more to both sides, to not
    /// run through the glyphs.
    ///
    /// Everything is in local units and relative to the origin of the run, so the band of an
    /// underline is below 0. Every glyph counts from its leftmost to its rightmost place in
    /// the band, without gaps such as the inside of a "g". Touching the band from outside is
    /// not enough. Glyphs without an outline, such as emoji made of pixels, are left out.
    pub fn intercepts(&self, top: f32, bottom: f32) -> Vec<Range<f32>> {
        // Also refuses NaN.
        if !(top < bottom && self.size > 0.0 && self.size.is_finite()) {
            return Vec::new();
        }
        let mut found: Vec<Range<f32>> = Vec::new();
        for glyph in self.glyphs.iter().filter(|glyph| glyph.offset.is_finite()) {
            let Some(outline) = self.font.outline(glyph.id) else {
                continue;
            };
            if !outline.is_finite() {
                continue;
            }
            // Moves the band to the glyph instead of every point to the band.
            let to_em = |y: f32| (y - glyph.offset.y) / self.size;
            if let Some(range) = extent_in_band(&outline, to_em(top), to_em(bottom)) {
                let to_local = |x: f32| glyph.offset.x + x * self.size;
                found.push(to_local(range.start)..to_local(range.end));
            }
        }
        // Marks and slanted glyphs may reach over their neighbors.
        found.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut merged: Vec<Range<f32>> = Vec::with_capacity(found.len());
        for range in found {
            match merged.last_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push(range),
            }
        }
        merged
    }
}

/// From the leftmost to the rightmost place of a filled path between two heights.
///
/// It is enough to look at the edges: whatever is filled in the band ends at an edge on
/// both sides.
fn extent_in_band(path: &Path, top: f32, bottom: f32) -> Option<Range<f32>> {
    let bounds = path.bounds();
    if bounds.bottom <= top || bounds.top >= bottom {
        return None;
    }
    let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
    let mut line = |a: Point, b: Point| {
        if let Some((x0, x1)) = clip_line(a, b, top, bottom) {
            left = left.min(x0).min(x1);
            right = right.max(x0).max(x1);
        }
    };
    let (mut start, mut from) = (Point::new(0.0, 0.0), Point::new(0.0, 0.0));
    for element in path.elements() {
        let to = match *element {
            PathElement::MoveTo(p) => {
                // Filling closes every contour.
                line(from, start);
                start = p;
                p
            }
            PathElement::LineTo(p) => {
                line(from, p);
                p
            }
            PathElement::QuadTo(control, p) => {
                curve(from, &mut line, |t| {
                    mix(mix(from, control, t), mix(control, p, t), t)
                });
                p
            }
            PathElement::CubicTo(control1, control2, p) => {
                curve(from, &mut line, |t| {
                    let middle = mix(control1, control2, t);
                    let a = mix(mix(from, control1, t), middle, t);
                    let b = mix(middle, mix(control2, p, t), t);
                    mix(a, b, t)
                });
                p
            }
            PathElement::Close => {
                line(from, start);
                start
            }
        };
        from = to;
    }
    line(from, start);
    (left < right).then_some(left..right)
}

/// Replaces a curve by lines. `at` is the place on it for 0 to 1.
fn curve(start: Point, line: &mut impl FnMut(Point, Point), at: impl Fn(f32) -> Point) {
    let mut from = start;
    for step in 1..=CURVE_STEPS {
        let to = at(f32::from(step) / f32::from(CURVE_STEPS));
        line(from, to);
        from = to;
    }
}

/// The x of both ends of the part of a line that is inside the band.
fn clip_line(a: Point, b: Point, top: f32, bottom: f32) -> Option<(f32, f32)> {
    if a.y == b.y {
        return (top < a.y && a.y < bottom).then_some((a.x, b.x));
    }
    // How far along the line the edges of the band are.
    let (t0, t1) = ((top - a.y) / (b.y - a.y), (bottom - a.y) / (b.y - a.y));
    let (enter, leave) = (t0.min(t1).max(0.0), t0.max(t1).min(1.0));
    (enter < leave).then(|| (mix(a, b, enter).x, mix(a, b, leave).x))
}

fn mix(a: Point, b: Point, t: f32) -> Point {
    Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FillRule, PathBuilder, Rect};

    /// 0: a square on the baseline, 1: a "U" hanging below it, 2: a circle of radius 0.5
    /// around the origin, 3: nothing, 4: a triangle that is not closed.
    struct Shapes;

    impl GlyphSource for Shapes {
        fn outline(&self, glyph: u32) -> Option<Path> {
            let mut path = PathBuilder::new();
            match glyph {
                0 => {
                    path.add_rect(Rect::from_ltrb(0.0, -1.0, 1.0, 0.0));
                }
                1 => {
                    path.add_rect(Rect::from_ltrb(0.0, -1.0, 0.2, 0.5));
                    path.add_rect(Rect::from_ltrb(0.8, -1.0, 1.0, 0.5));
                }
                2 => {
                    let k = 0.5 * 0.552_284_8;
                    let p = Point::new;
                    path.move_to(p(0.5, 0.0))
                        .cubic_to(p(0.5, k), p(k, 0.5), p(0.0, 0.5))
                        .cubic_to(p(-k, 0.5), p(-0.5, k), p(-0.5, 0.0))
                        .cubic_to(p(-0.5, -k), p(-k, -0.5), p(0.0, -0.5))
                        .cubic_to(p(k, -0.5), p(0.5, -k), p(0.5, 0.0))
                        .close();
                }
                4 => {
                    let p = Point::new;
                    path.move_to(p(0.0, 0.0))
                        .line_to(p(1.0, 0.0))
                        .line_to(p(1.0, 1.0));
                }
                _ => return None,
            }
            Some(path.finish(FillRule::NonZero))
        }

        fn image(&self, _: u32, _: f32) -> Option<GlyphImage> {
            None
        }
    }

    fn run(size: f32, glyphs: &[(u32, f32, f32)]) -> GlyphRun {
        let glyphs = glyphs.iter().map(|&(id, x, y)| PositionedGlyph {
            id,
            offset: Point::new(x, y),
        });
        GlyphRun {
            font: Font::new(Shapes),
            size,
            glyphs: glyphs.collect(),
        }
    }

    #[test]
    fn intercepts_are_in_local_units_and_leave_out_what_only_touches() {
        let run = run(10.0, &[(0, 0.0, 0.0), (1, 20.0, 0.0), (3, 30.0, 0.0)]);
        assert_eq!(run.intercepts(0.0, 2.0), vec![20.0..30.0]);
        assert_eq!(run.intercepts(-2.0, 2.0), vec![0.0..10.0, 20.0..30.0]);
        assert_eq!(run.intercepts(5.0, 7.0), vec![]);
        assert_eq!(run.intercepts(-99.0, -10.0), vec![]);
        // Between all edges that lie flat, there are still those at the sides.
        assert_eq!(run.intercepts(1.0, 1.5), vec![20.0..30.0]);
    }

    #[test]
    fn intercepts_follow_curves_and_offsets() {
        let run = run(100.0, &[(2, 200.0, 10.0)]);
        // 30 to 40 below the center of a circle of radius 50.
        let found = run.intercepts(40.0, 50.0);
        assert_eq!(found.len(), 1);
        assert!((found[0].start - 160.0).abs() < 0.2, "{found:?}");
        assert!((found[0].end - 240.0).abs() < 0.2, "{found:?}");
    }

    #[test]
    fn intercepts_close_open_contours_and_join_what_overlaps() {
        let open = run(10.0, &[(4, 0.0, 0.0)]);
        let found = open.intercepts(5.0, 6.0);
        assert_eq!(found, vec![5.0..10.0]);
        // Not in the order of x.
        let marks = run(10.0, &[(0, 25.0, 0.0), (0, 8.0, 0.0), (0, 0.0, 0.0)]);
        assert_eq!(marks.intercepts(-5.0, -4.0), vec![0.0..18.0, 25.0..35.0]);
    }

    #[test]
    fn intercepts_of_bad_input_are_empty() {
        let good = run(10.0, &[(0, 0.0, 0.0), (0, f32::NAN, 0.0)]);
        assert_eq!(good.intercepts(-5.0, -4.0), vec![0.0..10.0]);
        assert_eq!(good.intercepts(f32::NEG_INFINITY, f32::INFINITY).len(), 1);
        for (top, bottom) in [
            (-4.0, -5.0),
            (-4.0, -4.0),
            (f32::NAN, 0.0),
            (-1.0, f32::NAN),
        ] {
            assert_eq!(good.intercepts(top, bottom), vec![]);
        }
        for size in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(run(size, &[(0, 0.0, 0.0)]).intercepts(-5.0, 5.0), vec![]);
        }
    }
}
