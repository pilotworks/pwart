use std::sync::Arc;

use crate::{
    Affine, BlendMode, Color, Filter, Image, Point, Program, Radius, Rect, Stroke, Style,
    color::unit,
};

/// Gradients shorter than this have no usable direction or size.
const MIN_GRADIENT_SIZE: f32 = 1e-6;

/// One color of a gradient.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    /// Position along the gradient, `0..=1`.
    pub offset: f32,
    pub color: Color,
}

impl Stop {
    pub const fn new(offset: f32, color: Color) -> Self {
        Self { offset, color }
    }
}

/// What a gradient or an image looks like outside its own area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TileMode {
    /// The edge color continues forever.
    #[default]
    Clamp,
    Repeat,
    /// Repeats, flipping every other copy.
    Mirror,
    /// Transparent.
    Decal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sampling {
    /// Hard-edged pixels.
    Nearest,
    /// Bilinear. Images that are shrunk to half their size or less are averaged first,
    /// so no pixel gets lost.
    #[default]
    Linear,
}

/// Where the color of each pixel comes from.
///
/// Coordinates are in the local space of the draw call. Gradients interpolate
/// premultiplied colors, as CSS does.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Shader {
    Solid(Color),
    LinearGradient {
        start: Point,
        end: Point,
        stops: Arc<[Stop]>,
        tile: TileMode,
    },
    RadialGradient {
        center: Point,
        radius: Radius,
        stops: Arc<[Stop]>,
        tile: TileMode,
    },
    /// From one circle to another. Unlike in a `RadialGradient`, they can have different
    /// centers, so this can look like a cone or a ball with a highlight. The same as
    /// `createRadialGradient` of the HTML canvas.
    ///
    /// Think of a circle that moves and grows evenly, painted over and over: each point has
    /// the color of the last circle that touches it. Points that none touches stay
    /// transparent.
    TwoCircleGradient {
        start_center: Point,
        /// A radius below zero stands for a circle that has yet to appear.
        start_radius: f32,
        end_center: Point,
        end_radius: f32,
        stops: Arc<[Stop]>,
        tile: TileMode,
    },
    /// Goes once around `center`, clockwise. Angles are in radians and 0 points
    /// right.
    ConicGradient {
        center: Point,
        start_angle: f32,
        stops: Arc<[Stop]>,
    },
    Image {
        image: Image,
        /// The part of the image to use, in pixels. Rounded out to whole pixels
        /// and limited to the image. Tiling repeats this part only.
        source: Rect,
        /// Maps image pixels to local space.
        transform: Affine,
        tile_x: TileMode,
        tile_y: TileMode,
        sampling: Sampling,
    },
    /// Computed for every point, see [`Program`].
    Program {
        program: Program,
        /// Numbers of all parameters, one after the other. Nothing is drawn if their count is
        /// wrong, or if one is not finite.
        params: Arc<[f32]>,
        /// For `texture(p)`, which is transparent without it. The edges continue forever.
        image: Option<Image>,
    },
}

impl Shader {
    /// The whole image at its natural size, with its corner at the origin.
    pub fn image(image: Image) -> Self {
        let source = Rect::from_ltrb(0.0, 0.0, image.width() as f32, image.height() as f32);
        Self::Image {
            image,
            source,
            transform: Affine::IDENTITY,
            tile_x: TileMode::Clamp,
            tile_y: TileMode::Clamp,
            sampling: Sampling::default(),
        }
    }

    /// Resolves the edge cases, so renderers only see shaders that have at least
    /// two sorted stops, a usable size and a source inside the image.
    ///
    /// `None` means there is nothing to draw.
    fn canonical(&self) -> Option<Self> {
        let mut shader = self.clone();
        let (is_finite, is_degenerate, stops) = match &mut shader {
            Self::Solid(_) => return Some(shader),
            Self::Program {
                program, params, ..
            } => {
                let is_usable =
                    params.len() == program.param_count() && params.iter().all(|v| v.is_finite());
                return is_usable.then_some(shader);
            }
            Self::LinearGradient {
                start, end, stops, ..
            } => (
                start.is_finite() && end.is_finite(),
                (end.x - start.x).hypot(end.y - start.y) < MIN_GRADIENT_SIZE,
                stops,
            ),
            Self::RadialGradient {
                center,
                radius,
                stops,
                ..
            } => (
                center.is_finite() && radius.x.is_finite() && radius.y.is_finite(),
                radius.x < MIN_GRADIENT_SIZE || radius.y < MIN_GRADIENT_SIZE,
                stops,
            ),
            Self::TwoCircleGradient {
                start_center,
                start_radius,
                end_center,
                end_radius,
                stops,
                ..
            } => {
                let (dx, dy) = (end_center.x - start_center.x, end_center.y - start_center.y);
                let grows = end_radius.max(*start_radius) > 0.0;
                let changes = dx.hypot(dy).max((*end_radius - *start_radius).abs());
                // The same circle twice says nothing about colors.
                if !grows || changes < MIN_GRADIENT_SIZE {
                    return None;
                }
                (
                    dx.is_finite() && dy.is_finite() && changes.is_finite(),
                    false,
                    stops,
                )
            }
            Self::ConicGradient {
                center,
                start_angle,
                stops,
            } => (center.is_finite() && start_angle.is_finite(), false, stops),
            Self::Image {
                image,
                source,
                transform,
                ..
            } => {
                let bounds = Rect::from_ltrb(0.0, 0.0, image.width() as f32, image.height() as f32);
                if !source.is_finite() || source.is_empty() {
                    return None;
                }
                *source = Rect::from_ltrb(
                    source.left.floor(),
                    source.top.floor(),
                    source.right.ceil(),
                    source.bottom.ceil(),
                )
                .intersection(bounds);
                let is_usable = !source.is_empty() && transform.inverse().is_some();
                return is_usable.then_some(shader);
            }
        };
        let last = stops.last()?.color;
        if !is_finite {
            return None;
        }
        if is_degenerate || stops.len() == 1 {
            return Some(Self::Solid(last));
        }
        if !is_sorted(stops) {
            *stops = sorted(stops);
        }
        Some(shader)
    }
}

fn is_sorted(stops: &[Stop]) -> bool {
    let in_range = stops.iter().all(|s| (0.0..=1.0).contains(&s.offset));
    in_range && stops.is_sorted_by(|a, b| a.offset <= b.offset)
}

/// Fixes offsets the way CSS does: none may be smaller than the one before it.
fn sorted(stops: &[Stop]) -> Arc<[Stop]> {
    let mut previous = 0.0;
    stops
        .iter()
        .map(|stop| {
            previous = unit(stop.offset).max(previous);
            Stop::new(previous, stop.color)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Paint {
    pub shader: Shader,
    /// Multiplied into the shader output.
    pub alpha: f32,
    pub blend: BlendMode,
    pub style: Style,
}

impl Paint {
    pub const fn fill(color: Color) -> Self {
        Self::new(Shader::Solid(color))
    }

    pub const fn new(shader: Shader) -> Self {
        Self {
            shader,
            alpha: 1.0,
            blend: BlendMode::SrcOver,
            style: Style::Fill,
        }
    }

    pub const fn with_blend(mut self, blend: BlendMode) -> Self {
        self.blend = blend;
        self
    }

    pub const fn with_alpha(mut self, alpha: f32) -> Self {
        self.alpha = alpha;
        self
    }

    pub fn with_stroke(mut self, stroke: Stroke) -> Self {
        self.style = Style::Stroke(stroke);
        self
    }

    /// Resolves edge cases. `None` means there is nothing to draw.
    pub(crate) fn canonical(&self) -> Option<Self> {
        if self.blend == BlendMode::Dst {
            return None;
        }
        Some(Self {
            shader: self.shader.canonical()?,
            alpha: unit(self.alpha),
            blend: self.blend,
            // Recorded with the command instead.
            style: Style::Fill,
        })
    }
}

/// How a finished layer is put on what is below it.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerPaint {
    /// Applied to the layer one after the other, before anything else.
    pub filters: Vec<Filter>,
    /// Applies to the layer as a whole, unlike the alpha of single shapes.
    pub alpha: f32,
    pub blend: BlendMode,
}

impl LayerPaint {
    pub const fn new() -> Self {
        Self {
            filters: Vec::new(),
            alpha: 1.0,
            blend: BlendMode::SrcOver,
        }
    }

    pub const fn with_alpha(mut self, alpha: f32) -> Self {
        self.alpha = alpha;
        self
    }

    pub const fn with_blend(mut self, blend: BlendMode) -> Self {
        self.blend = blend;
        self
    }

    /// Adds a filter after those that are already there.
    pub fn with_filter(mut self, filter: Filter) -> Self {
        self.filters.push(filter);
        self
    }

    pub(crate) fn canonical(&self) -> Self {
        Self {
            filters: self.filters.iter().filter_map(Filter::canonical).collect(),
            alpha: unit(self.alpha),
            blend: self.blend,
        }
    }
}

impl Default for LayerPaint {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AlphaType;

    fn linear(end: Point, stops: &[(f32, Color)]) -> Shader {
        Shader::LinearGradient {
            start: Point::new(0.0, 0.0),
            end,
            stops: stops.iter().map(|(o, c)| Stop::new(*o, *c)).collect(),
            tile: TileMode::Clamp,
        }
    }

    const RIGHT: Point = Point::new(10.0, 0.0);
    const TWO: [(f32, Color); 2] = [(0.0, Color::BLACK), (1.0, Color::WHITE)];

    #[test]
    fn gradients_without_a_choice_of_color_become_solid() {
        let white = Some(Shader::Solid(Color::WHITE));
        assert_eq!(linear(RIGHT, &[]).canonical(), None);
        assert_eq!(linear(RIGHT, &[(0.3, Color::WHITE)]).canonical(), white);
        assert_eq!(linear(Point::new(0.0, 0.0), &TWO).canonical(), white);
    }

    #[test]
    fn gradients_with_bad_geometry_draw_nothing() {
        assert_eq!(linear(Point::new(f32::NAN, 0.0), &TWO).canonical(), None);
    }

    #[test]
    fn two_equal_circles_draw_nothing() {
        let gradient = |end_center, end_radius| Shader::TwoCircleGradient {
            start_center: Point::new(1.0, 2.0),
            start_radius: 3.0,
            end_center,
            end_radius,
            stops: [Stop::new(0.0, Color::BLACK), Stop::new(1.0, Color::WHITE)].into(),
            tile: TileMode::Clamp,
        };
        assert_eq!(gradient(Point::new(1.0, 2.0), 3.0).canonical(), None);
        assert_eq!(gradient(Point::new(f32::NAN, 2.0), 5.0).canonical(), None);
        assert_eq!(
            gradient(Point::new(1.0, 2.0), f32::INFINITY).canonical(),
            None
        );
        assert!(gradient(Point::new(1.0, 2.0), 4.0).canonical().is_some());
    }

    #[test]
    fn stops_are_clamped_and_never_go_back() {
        let c = Color::BLACK;
        let offsets = [(-1.0, c), (0.6, c), (0.2, c), (f32::NAN, c), (7.0, c)];
        let Some(Shader::LinearGradient { stops, .. }) = linear(RIGHT, &offsets).canonical() else {
            panic!("expected a gradient");
        };
        let offsets: Vec<f32> = stops.iter().map(|s| s.offset).collect();
        assert_eq!(offsets, [0.0, 0.6, 0.6, 0.6, 1.0]);
    }

    #[test]
    fn image_source_is_rounded_out_and_limited() {
        let image = Image::from_rgba8(4, 4, vec![0; 64], AlphaType::Premultiplied).unwrap();
        let with_source = |rect| {
            let mut shader = Shader::image(image.clone());
            if let Shader::Image { source, .. } = &mut shader {
                *source = rect;
            }
            shader.canonical()
        };
        let Some(Shader::Image { source, .. }) = with_source(Rect::from_ltrb(1.5, -3.0, 2.5, 99.0))
        else {
            panic!("expected an image");
        };
        assert_eq!(source, Rect::from_ltrb(1.0, 0.0, 3.0, 4.0));
        assert_eq!(with_source(Rect::from_ltrb(5.0, 0.0, 9.0, 4.0)), None);
    }
}
