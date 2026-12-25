use std::sync::Arc;

use crate::{
    Affine, BlendMode, Color, Filter, Image, PaintStyle, Point, Program, Radius, Rect, Stroke,
    color::unit,
};

/// Gradients shorter than this have no usable direction or size.
const MIN_GRADIENT_SIZE: f32 = 1e-6;

/// One color of a gradient.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorStop {
    /// Position along the gradient, `0..=1`.
    pub offset: f32,
    pub color: Color,
}

impl ColorStop {
    /// `offset` goes from 0 at the start to 1 at the end.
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
    /// Starts over.
    Repeat,
    /// Repeats, flipping every other copy.
    Mirror,
    /// Transparent.
    Decal,
}

/// How to find colors between the pixels of an image.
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
    /// The same color everywhere.
    Solid(Color),
    /// Along the line from `start` to `end`.
    LinearGradient {
        start: Point,
        end: Point,
        stops: Arc<[ColorStop]>,
        tile: TileMode,
    },
    /// From `center` outward to an ellipse with this `radius`.
    RadialGradient {
        center: Point,
        radius: Radius,
        stops: Arc<[ColorStop]>,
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
        stops: Arc<[ColorStop]>,
        tile: TileMode,
    },
    /// Goes once around `center`, clockwise. Angles are in radians and 0 points
    /// right.
    ConicGradient {
        center: Point,
        /// In radians. 0 points right.
        start_angle: f32,
        stops: Arc<[ColorStop]>,
    },
    /// An image, tiled if necessary. See [`Shader::image`] for the simple case.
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
    /// From one point to another. Continues with the colors at the ends, see
    /// [`with_tile_mode`](Self::with_tile_mode).
    pub fn linear_gradient(start: Point, end: Point, stops: &[(f32, Color)]) -> Self {
        Self::LinearGradient {
            start,
            end,
            stops: color_stops(stops),
            tile: TileMode::Clamp,
        }
    }

    /// From the center to the edge of a circle, or of an ellipse if the radius is different
    /// along x and y.
    pub fn radial_gradient(center: Point, radius: Radius, stops: &[(f32, Color)]) -> Self {
        Self::RadialGradient {
            center,
            radius,
            stops: color_stops(stops),
            tile: TileMode::Clamp,
        }
    }

    /// Once around a point, clockwise from an angle in radians. 0 points right.
    pub fn conic_gradient(center: Point, start_angle: f32, stops: &[(f32, Color)]) -> Self {
        Self::ConicGradient {
            center,
            start_angle,
            stops: color_stops(stops),
        }
    }

    /// Computes the color of each point. `params` are the numbers of all parameters.
    pub fn program(program: &Program, params: &[f32]) -> Self {
        Self::Program {
            program: program.clone(),
            params: params.into(),
            image: None,
        }
    }

    /// Says what comes after the ends of a gradient, or after all four edges of an image.
    /// Changes nothing for other shaders.
    #[must_use]
    pub fn with_tile_mode(mut self, mode: TileMode) -> Self {
        match &mut self {
            Self::LinearGradient { tile, .. }
            | Self::RadialGradient { tile, .. }
            | Self::TwoCircleGradient { tile, .. } => *tile = mode,
            Self::Image { tile_x, tile_y, .. } => (*tile_x, *tile_y) = (mode, mode),
            Self::Solid(_) | Self::ConicGradient { .. } | Self::Program { .. } => {}
        }
        self
    }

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

fn color_stops(stops: &[(f32, Color)]) -> Arc<[ColorStop]> {
    let stop = |(offset, color): &(f32, Color)| ColorStop::new(*offset, *color);
    stops.iter().map(stop).collect()
}

impl From<Color> for Paint {
    fn from(color: Color) -> Self {
        Self::solid(color)
    }
}

fn is_sorted(stops: &[ColorStop]) -> bool {
    let in_range = stops.iter().all(|s| (0.0..=1.0).contains(&s.offset));
    in_range && stops.is_sorted_by(|a, b| a.offset <= b.offset)
}

/// Fixes offsets the way CSS does: none may be smaller than the one before it.
fn sorted(stops: &[ColorStop]) -> Arc<[ColorStop]> {
    let mut previous = 0.0;
    stops
        .iter()
        .map(|stop| {
            previous = unit(stop.offset).max(previous);
            ColorStop::new(previous, stop.color)
        })
        .collect()
}

/// How to draw a shape: with which colors, filled or as a line.
#[derive(Clone, Debug, PartialEq)]
pub struct Paint {
    pub shader: Shader,
    /// Multiplied into the shader output.
    pub alpha: f32,
    pub blend: BlendMode,
    pub style: PaintStyle,
}

impl Paint {
    /// Fills shapes with a single color.
    pub const fn solid(color: Color) -> Self {
        Self::new(Shader::Solid(color))
    }

    /// Fills shapes with the colors of a shader.
    pub const fn new(shader: Shader) -> Self {
        Self {
            shader,
            alpha: 1.0,
            blend: BlendMode::SrcOver,
            style: PaintStyle::Fill,
        }
    }

    /// Sets how it is combined with what is below.
    pub const fn with_blend(mut self, blend: BlendMode) -> Self {
        self.blend = blend;
        self
    }

    /// Multiplies the alpha of all its colors. From 0 to 1.
    pub const fn with_alpha(mut self, alpha: f32) -> Self {
        self.alpha = alpha;
        self
    }

    /// Draws along the edge of shapes instead of filling them.
    pub fn with_stroke(mut self, stroke: Stroke) -> Self {
        self.style = PaintStyle::Stroke(stroke);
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
            style: PaintStyle::Fill,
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
    /// Changes nothing: opaque, without filters.
    pub const fn new() -> Self {
        Self {
            filters: Vec::new(),
            alpha: 1.0,
            blend: BlendMode::SrcOver,
        }
    }

    /// Sets the opacity of the layer as a whole. From 0 to 1.
    pub const fn with_alpha(mut self, alpha: f32) -> Self {
        self.alpha = alpha;
        self
    }

    /// Sets how the layer is combined with what is below.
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
            stops: stops.iter().map(|(o, c)| ColorStop::new(*o, *c)).collect(),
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
            stops: [
                ColorStop::new(0.0, Color::BLACK),
                ColorStop::new(1.0, Color::WHITE),
            ]
            .into(),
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
