//! Where every box goes. A parent tells its children how wide they are, and they answer
//! how high they get. Only then, the parent decides where they are.
//!
//! All positions are relative to the parent, so a result can be used in several places.

use std::rc::Rc;

use pwart::{Image, Point, Rect};

use crate::{
    boxes::{BoxNode, Content, Marker},
    inline::Lines,
    style::{Length, Sides, Style},
    text::{Typesetter, Word},
};

/// What a parent tells its child. Both sizes include padding and border.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Space {
    pub width: f32,
    /// `None` if the content decides.
    pub height: Option<f32>,
    /// Width of the parent, without its padding and border. For percentages.
    pub container: f32,
    /// Whether margins of children stay inside. Otherwise, the one at the top is that of
    /// the box as well, see [`Margin`].
    pub keeps_margins: bool,
}

/// A box with its final size.
#[derive(Debug)]
pub struct Fragment {
    pub style: Rc<Style>,
    pub width: f32,
    pub height: f32,
    /// From the top left corner of the border to theirs.
    pub children: Vec<(Point, Rc<Fragment>)>,
    pub lines: Option<(Point, Lines)>,
    pub image: Option<(Rect, Image)>,
    pub marker: Option<PlacedMarker>,
    /// Of the first and the last line inside, from the top.
    pub baselines: Option<(f32, f32)>,
}

#[derive(Debug)]
pub enum PlacedMarker {
    Disc(Rect),
    Circle(Rect),
    /// With the start of its baseline.
    Number(Point, Rc<Word>),
}

/// Margins that touch each other overlap: the largest positive and the most negative one
/// are added.
#[derive(Clone, Copy, Debug, Default)]
struct Margin {
    positive: f32,
    negative: f32,
}

impl Margin {
    fn new(v: f32) -> Self {
        Self {
            positive: v.max(0.0),
            negative: v.min(0.0),
        }
    }

    fn join(self, other: Self) -> Self {
        Self {
            positive: self.positive.max(other.positive),
            negative: self.negative.min(other.negative),
        }
    }

    fn sum(self) -> f32 {
        self.positive + self.negative
    }
}

/// Children, and how they fill the box of their parent.
#[derive(Default)]
pub struct Placed {
    pub children: Vec<(Point, Rc<Fragment>)>,
    pub height: f32,
}

pub struct Layout<'t> {
    pub typesetter: &'t mut Typesetter,
}

impl Layout<'_> {
    /// Lays out a whole page. It is as high as its content.
    pub fn page(&mut self, root: &BoxNode, width: f32) -> Rc<Fragment> {
        let space = Space {
            width,
            height: None,
            container: width,
            keeps_margins: true,
        };
        self.layout(root, space)
    }

    pub fn layout(&mut self, node: &BoxNode, space: Space) -> Rc<Fragment> {
        let known = node.layouts.borrow();
        if let Some((_, fragment)) = known.iter().find(|(s, _)| *s == space) {
            return fragment.clone();
        }
        drop(known);
        let fragment = Rc::new(self.layout_anew(node, space));
        node.layouts.borrow_mut().push((space, fragment.clone()));
        fragment
    }

    fn layout_anew(&mut self, node: &BoxNode, space: Space) -> Fragment {
        let style = &node.style;
        let frame = frame(style, Some(space.container));
        let inner_width = (space.width - frame.left - frame.right).max(0.0);
        let frame_height = frame.top + frame.bottom;
        let height = space
            .height
            .or_else(|| specified_height(style, frame_height));
        let limit = |height: f32| limit_height(style, frame_height, height);
        let inner_height = height.map(|height| (limit(height) - frame_height).max(0.0));

        let origin = Point::new(frame.left, frame.top);
        let mut placed = Placed::default();
        let (mut lines, mut image) = (None, None);
        match &node.content {
            Content::Blocks(blocks) => placed = self.blocks(node, blocks, inner_width, space),
            Content::Flex(items) => {
                placed = self.flex(style, items, inner_width, inner_height);
            }
            Content::Inline(items) => {
                let result = self.lines(items, style, inner_width);
                placed.height = result.height;
                lines = Some((origin, result));
            }
            Content::Image(content) => {
                let (_, height) = self.image_size(node, content, Some(space.container));
                placed.height = (height - frame_height).max(0.0);
                let height = inner_height.unwrap_or(placed.height);
                let rect = Rect::from_xywh(origin.x, origin.y, inner_width, height);
                image = Some((rect, content.clone()));
            }
        }
        for (position, _) in &mut placed.children {
            *position = Point::new(position.x + origin.x, position.y + origin.y);
        }
        let of_lines = lines.as_ref().and_then(|(_, lines)| lines.baselines);
        let of_child = |(position, child): &(Point, Rc<Fragment>)| {
            let (first, last) = child.baselines?;
            Some((first + position.y, last + position.y))
        };
        let baselines = of_lines
            .map(|(first, last)| (first + origin.y, last + origin.y))
            .or_else(|| {
                let first = placed.children.iter().find_map(of_child)?;
                let last = placed.children.iter().rev().find_map(of_child)?;
                Some((first.0, last.1))
            });
        Fragment {
            style: style.clone(),
            width: space.width,
            height: limit(height.unwrap_or(placed.height + frame_height)),
            children: placed.children,
            lines,
            image,
            marker: self.place_marker(node, baselines),
            baselines,
        }
    }

    /// One below the other, with overlapping margins.
    fn blocks(&mut self, node: &BoxNode, blocks: &[BoxNode], width: f32, space: Space) -> Placed {
        let mut placed = Placed::default();
        let mut margin = Margin::default();
        // As long as nothing but margins has come, they belong to the parent.
        let mut is_outside = !space.keeps_margins && joins_first_child(node);
        for block in blocks {
            margin = margin.join(margin_above(block, width));
            let x = |child_width: f32| {
                let sides = block.style.margin.map(|m| m.resolve(Some(width)));
                let free = width - child_width;
                match (sides.left, sides.right) {
                    (None, None) => (free / 2.0).max(0.0),
                    (None, Some(right)) => (free - right).max(0.0),
                    (Some(left), _) => left,
                }
            };
            let child_width = self.block_width(block, width);
            let child_space = Space {
                width: child_width,
                height: None,
                container: width,
                keeps_margins: false,
            };
            let fragment = self.layout(block, child_space);
            if is_empty(block) {
                // The margins above and below it touch as well.
                let position = Point::new(x(child_width), placed.height);
                placed.children.push((position, fragment));
                margin = margin.join(margin_below(block, width));
                continue;
            }
            if !std::mem::take(&mut is_outside) {
                placed.height += margin.sum();
            }
            let position = Point::new(x(child_width), placed.height);
            placed.height += fragment.height;
            placed.children.push((position, fragment));
            margin = margin_below(block, width);
        }
        let is_outside = is_outside || (!space.keeps_margins && joins_last_child(node));
        if !is_outside {
            placed.height += margin.sum();
        }
        placed.height = placed.height.max(0.0);
        placed
    }

    /// Blocks are as wide as possible.
    fn block_width(&mut self, node: &BoxNode, container: f32) -> f32 {
        let whole = Some(container);
        let auto = match &node.content {
            Content::Image(image) => return self.image_size(node, image, whole).0,
            _ => container - horizontal_margins(&node.style, whole),
        };
        let width = specified_width(&node.style, whole).unwrap_or(auto);
        limit_width(&node.style, whole, width)
    }

    /// Other boxes are as wide as their content, if there is enough space.
    pub fn fitting_width(&mut self, node: &BoxNode, container: Option<f32>, available: f32) -> f32 {
        if let Content::Image(image) = &node.content {
            return self.image_size(node, image, container).0;
        }
        let width = specified_width(&node.style, container).unwrap_or_else(|| {
            let (min, max) = self.content_widths(node);
            max.min(available).max(min)
        });
        limit_width(&node.style, container, width)
    }

    /// With as many line breaks as possible, and without any. Includes padding and border.
    /// Percentages do not count, because they depend on the result.
    pub fn content_widths(&mut self, node: &BoxNode) -> (f32, f32) {
        if let Some(known) = node.content_widths.get() {
            return known;
        }
        let (min, max) = match &node.content {
            Content::Blocks(blocks) => blocks.iter().fold((0.0, 0.0), |(min, max), block| {
                let (block_min, block_max) = self.outer_widths(block);
                (block_min.max(min), block_max.max(max))
            }),
            Content::Flex(items) => self.flex_widths(&node.style, items),
            Content::Inline(items) => (
                self.longest_line(items, 0.0),
                self.longest_line(items, f32::INFINITY),
            ),
            Content::Image(image) => {
                let (width, _) = self.image_size(node, image, None);
                (width, width)
            }
        };
        let frame = match &node.content {
            Content::Image(_) => 0.0,
            _ => horizontal(frame(&node.style, None)),
        };
        let result = (min + frame, max + frame);
        node.content_widths.set(Some(result));
        result
    }

    /// The same with margins, and with the sizes that the style asks for.
    pub fn outer_widths(&mut self, node: &BoxNode) -> (f32, f32) {
        let (min, max) = match specified_width(&node.style, None) {
            Some(width) => (width, width),
            None => self.content_widths(node),
        };
        let margins = horizontal_margins(&node.style, None);
        let limit = |width| limit_width(&node.style, None, width) + margins;
        (limit(min), limit(max))
    }

    /// Keeps the proportions if only one side is given. Includes padding and border.
    fn image_size(&self, node: &BoxNode, image: &Image, container: Option<f32>) -> (f32, f32) {
        let style = &node.style;
        let frame = frame(style, container);
        let (across, down) = (horizontal(frame), frame.top + frame.bottom);
        let ratio = image.height().max(1) as f32 / image.width().max(1) as f32;
        let height = specified_height(style, down);
        let natural = || match height {
            Some(height) => (height - down) / ratio + across,
            None => image.width() as f32 + across,
        };
        let width = specified_width(style, container).unwrap_or_else(natural);
        let width = limit_width(style, container, width);
        let height = height.unwrap_or((width - across) * ratio + down);
        (width, limit_height(style, down, height))
    }

    fn place_marker(
        &mut self,
        node: &BoxNode,
        baselines: Option<(f32, f32)>,
    ) -> Option<PlacedMarker> {
        let ascent = self.typesetter.metrics(&node.style).ascent;
        let baseline = baselines.map_or(ascent, |(first, _)| first);
        Some(match node.marker.as_ref()? {
            // The proportions of Chrome.
            marker @ (Marker::Disc | Marker::Circle) => {
                let size = ((ascent * 2.0 / 3.0 + 1.0) / 2.0).floor();
                let top = baseline - ascent + (ascent / 2.0).floor();
                let rect = Rect::from_xywh(-7.0 - size, top, size, size);
                match marker {
                    Marker::Circle => PlacedMarker::Circle(rect),
                    _ => PlacedMarker::Disc(rect),
                }
            }
            Marker::Number(number) => {
                let word = self.typesetter.word(&format!("{number}. "), &node.style);
                PlacedMarker::Number(Point::new(-word.advance, baseline), word)
            }
        })
    }
}

/// Widths of padding and border.
pub fn frame(style: &Style, container: Option<f32>) -> Sides<f32> {
    let padding = style.padding.map(|p| p.resolve(container).unwrap_or(0.0));
    let border = style.border_width;
    Sides {
        top: padding.top + border.top,
        right: padding.right + border.right,
        bottom: padding.bottom + border.bottom,
        left: padding.left + border.left,
    }
}

pub fn horizontal(sides: Sides<f32>) -> f32 {
    sides.left + sides.right
}

fn horizontal_margins(style: &Style, container: Option<f32>) -> f32 {
    horizontal(style.margin.map(|m| m.resolve(container).unwrap_or(0.0)))
}

/// A size from CSS, with the padding and border that it may not include.
fn with_frame(style: &Style, size: f32, frame: f32) -> f32 {
    if style.is_border_box {
        size.max(frame)
    } else {
        size + frame
    }
}

pub fn specified_width(style: &Style, container: Option<f32>) -> Option<f32> {
    let width = style.width.resolve(container)?;
    Some(with_frame(
        style,
        width,
        horizontal(frame(style, container)),
    ))
}

pub fn limit_width(style: &Style, container: Option<f32>, width: f32) -> f32 {
    let frame = horizontal(frame(style, container));
    let resolve = |l: Length| Some(with_frame(style, l.resolve(container)?, frame));
    let max = resolve(style.max_width).unwrap_or(f32::INFINITY);
    let min = resolve(style.min_width).unwrap_or(0.0).max(frame);
    width.min(max).max(min)
}

/// Percentages of the height are not supported, and count as `auto`.
pub fn specified_height(style: &Style, frame: f32) -> Option<f32> {
    Some(with_frame(style, style.height.resolve(None)?, frame))
}

pub fn limit_height(style: &Style, frame: f32, height: f32) -> f32 {
    let resolve = |l: Length| Some(with_frame(style, l.resolve(None)?, frame));
    let max = resolve(style.max_height).unwrap_or(f32::INFINITY);
    let min = resolve(style.min_height).unwrap_or(0.0).max(frame);
    height.min(max).max(min)
}

/// Whether nothing separates the margin above a box from that of its first child.
fn joins_first_child(node: &BoxNode) -> bool {
    let style = &node.style;
    let is_open = style.border_width.top == 0.0 && style.padding.top == Length::ZERO;
    matches!(node.content, Content::Blocks(_)) && is_open && !style.clips
}

fn joins_last_child(node: &BoxNode) -> bool {
    let style = &node.style;
    let is_open = style.border_width.bottom == 0.0 && style.padding.bottom == Length::ZERO;
    let is_as_high = style.height.resolve(None).is_none() && style.min_height == Length::Auto;
    matches!(node.content, Content::Blocks(_)) && is_open && is_as_high && !style.clips
}

/// Whether a box has no height, and nothing between its margins.
fn is_empty(node: &BoxNode) -> bool {
    let style = &node.style;
    let has_content = match &node.content {
        Content::Blocks(blocks) => !blocks.iter().all(is_empty),
        Content::Inline(items) => !items.is_empty(),
        Content::Flex(_) | Content::Image(_) => true,
    };
    let is_zero = |l: Length| l.resolve(None).unwrap_or(0.0) == 0.0;
    let Sides { top, bottom, .. } = frame(style, Some(1.0));
    !has_content && top + bottom == 0.0 && is_zero(style.height) && is_zero(style.min_height)
}

fn margin_above(node: &BoxNode, container: f32) -> Margin {
    let own = Margin::new(
        node.style
            .margin
            .top
            .resolve(Some(container))
            .unwrap_or(0.0),
    );
    match &node.content {
        Content::Blocks(blocks) if joins_first_child(node) => {
            join_margins(own, blocks.iter(), container, margin_above, margin_below)
        }
        _ => own,
    }
}

fn margin_below(node: &BoxNode, container: f32) -> Margin {
    let own = node.style.margin.bottom.resolve(Some(container));
    let own = Margin::new(own.unwrap_or(0.0));
    match &node.content {
        Content::Blocks(blocks) if joins_last_child(node) => join_margins(
            own,
            blocks.iter().rev(),
            container,
            margin_below,
            margin_above,
        ),
        _ => own,
    }
}

/// Goes on through empty boxes until the first one that is not.
fn join_margins<'b>(
    own: Margin,
    blocks: impl Iterator<Item = &'b BoxNode>,
    container: f32,
    near: fn(&BoxNode, f32) -> Margin,
    far: fn(&BoxNode, f32) -> Margin,
) -> Margin {
    let mut margin = own;
    for block in blocks {
        margin = margin.join(near(block, container));
        if !is_empty(block) {
            break;
        }
        margin = margin.join(far(block, container));
    }
    margin
}
