//! Flexbox: items next to each other that share the space. Follows chapter 9 of the
//! specification <https://www.w3.org/TR/css-flexbox-1/#layout-algorithm>, without
//! `order`, reversed directions, `baseline`, and columns that wrap.
//!
//! The *main* axis is the one along which items follow each other.

use std::rc::Rc;

use pwart::Point;

use crate::{
    boxes::BoxNode,
    layout::{
        Fragment, Layout, Placed, Space, frame, horizontal, limit_height, limit_width,
        specified_height, specified_width,
    },
    style::{Align, Justify, Length, Sides, Style},
};

/// All sizes include padding and border, but no margins.
struct FlexItem<'b> {
    node: &'b BoxNode,
    /// `None` for `auto`.
    margin: Sides<Option<f32>>,
    /// Size along the main axis before anything grows or shrinks.
    basis: f32,
    /// Padding and border along the main axis. This part never shrinks.
    frame: f32,
    min: f32,
    max: f32,
    /// The result along the main axis.
    size: f32,
    is_frozen: bool,
}

impl FlexItem<'_> {
    /// Before and after, along the main axis.
    fn main_margins(&self, is_column: bool) -> (Option<f32>, Option<f32>) {
        if is_column {
            (self.margin.top, self.margin.bottom)
        } else {
            (self.margin.left, self.margin.right)
        }
    }

    fn margin_sum(&self, is_column: bool) -> f32 {
        let (before, after) = self.main_margins(is_column);
        before.unwrap_or(0.0) + after.unwrap_or(0.0)
    }

    fn limit(&self, size: f32) -> f32 {
        size.min(self.max).max(self.min)
    }

    fn outer_height(&self, fragment: &Fragment) -> f32 {
        fragment.height + self.margin.top.unwrap_or(0.0) + self.margin.bottom.unwrap_or(0.0)
    }
}

impl Layout<'_> {
    pub fn flex(
        &mut self,
        style: &Style,
        items: &[BoxNode],
        width: f32,
        height: Option<f32>,
    ) -> Placed {
        if style.is_column {
            self.flex_column(style, items, width, height)
        } else {
            self.flex_rows(style, items, width, height)
        }
    }

    /// Smallest and largest useful width of the content.
    pub fn flex_widths(&mut self, style: &Style, items: &[BoxNode]) -> (f32, f32) {
        let widths: Vec<_> = items.iter().map(|item| self.outer_widths(item)).collect();
        let largest = |of: fn(&(f32, f32)) -> f32| widths.iter().map(of).fold(0.0, f32::max);
        if style.is_column {
            return (largest(|w| w.0), largest(|w| w.1));
        }
        let gaps = style.gap.1 * widths.len().saturating_sub(1) as f32;
        let sum = |of: fn(&(f32, f32)) -> f32| widths.iter().map(of).sum::<f32>() + gaps;
        let min = if style.wraps_items {
            largest(|w| w.0)
        } else {
            sum(|w| w.0)
        };
        (min, sum(|w| w.1))
    }

    fn flex_rows(
        &mut self,
        style: &Style,
        nodes: &[BoxNode],
        width: f32,
        height: Option<f32>,
    ) -> Placed {
        let mut items = Vec::new();
        for node in nodes {
            items.push(self.row_item(node, width));
        }
        let gap = style.gap.1;
        let mut rows: Vec<Vec<FlexItem>> = Vec::new();
        let mut used = 0.0;
        for item in items {
            let size = item.limit(item.basis) + item.margin_sum(false);
            match rows.last_mut() {
                Some(row) if !style.wraps_items || used + gap + size <= width + 0.01 => {
                    used += gap + size;
                    row.push(item);
                }
                _ => {
                    used = size;
                    rows.push(vec![item]);
                }
            }
        }

        let mut placed = Placed::default();
        let is_single = !style.wraps_items;
        for (index, mut row) in rows.into_iter().enumerate() {
            let free = distribute(&mut row, width, gap, false);
            let mut fragments = Vec::new();
            for item in &row {
                fragments.push(self.row_fragment(item, width, None));
            }
            let content = row.iter().zip(&fragments);
            let content = content
                .map(|(item, f)| item.outer_height(f))
                .fold(0.0, f32::max);
            let row_height = height.filter(|_| is_single).unwrap_or(content);

            if index > 0 {
                placed.height += style.gap.0;
            }
            let positions = positions(&row, style.justify, free, gap, false);
            for ((item, mut fragment), x) in row.iter().zip(fragments).zip(positions) {
                let node = &item.node.style;
                let align = node.align_self.unwrap_or(style.align_items);
                let has_auto = item.margin.top.is_none() || item.margin.bottom.is_none();
                let is_auto = node.height.resolve(None).is_none();
                if align == Align::Stretch && is_auto && !has_auto {
                    let margins = item.outer_height(&fragment) - fragment.height;
                    let height = (row_height - margins).max(0.0);
                    fragment = self.row_fragment(item, width, Some(height));
                }
                let free = row_height - item.outer_height(&fragment);
                let y = across(align, item.margin.top, item.margin.bottom, free);
                placed
                    .children
                    .push((Point::new(x, placed.height + y), fragment));
            }
            placed.height += row_height;
        }
        placed
    }

    fn row_item<'b>(&mut self, node: &'b BoxNode, container: f32) -> FlexItem<'b> {
        let style = &node.style;
        let whole = Some(container);
        let frame = horizontal(frame(style, whole));
        let (content_min, content_max) = self.content_widths(node);
        let specified = specified_width(style, whole);
        let basis = match style.basis.resolve(whole) {
            Some(basis) if style.is_border_box => basis.max(frame),
            Some(basis) => basis + frame,
            None => specified.unwrap_or(content_max),
        };
        // Text does not get narrower than its longest word, unless the style says so.
        let min = match style.min_width {
            Length::Auto if style.clips => frame,
            Length::Auto => {
                let min = specified.map_or(content_min, |width| width.min(content_min));
                limit_width(style, whole, min)
            }
            _ => limit_width(style, whole, 0.0),
        };
        FlexItem {
            node,
            margin: style.margin.map(|m| m.resolve(whole)),
            basis,
            frame,
            min,
            max: limit_width(style, whole, f32::INFINITY),
            size: 0.0,
            is_frozen: false,
        }
    }

    fn row_fragment(
        &mut self,
        item: &FlexItem,
        container: f32,
        height: Option<f32>,
    ) -> Rc<Fragment> {
        let space = Space {
            width: item.size,
            height,
            container,
            keeps_margins: true,
        };
        self.layout(item.node, space)
    }

    fn flex_column(
        &mut self,
        style: &Style,
        nodes: &[BoxNode],
        width: f32,
        height: Option<f32>,
    ) -> Placed {
        let whole = Some(width);
        let mut items = Vec::new();
        let mut spaces = Vec::new();
        for node in nodes {
            let own = &node.style;
            let margin = own.margin.map(|m| m.resolve(whole));
            let margins = margin.left.unwrap_or(0.0) + margin.right.unwrap_or(0.0);
            let align = own.align_self.unwrap_or(style.align_items);
            let is_centered = margin.left.is_none() || margin.right.is_none();
            let fitting = self.fitting_width(node, whole, width - margins);
            let is_free = own.width.resolve(whole).is_none();
            let is_image = matches!(node.content, crate::boxes::Content::Image(_));
            let item_width = if align == Align::Stretch && is_free && !is_centered && !is_image {
                limit_width(own, whole, width - margins)
            } else {
                fitting
            };
            let space = Space {
                width: item_width,
                height: None,
                container: width,
                keeps_margins: true,
            };
            let natural = self.layout(node, space).height;
            let sides = frame(own, whole);
            let frame = sides.top + sides.bottom;
            let basis = match own.basis {
                // Without a definite height, percentages are like `auto`.
                Length::Px(basis) if own.is_border_box => basis.max(frame),
                Length::Px(basis) => basis + frame,
                Length::Fraction(v) if v == 0.0 && height.is_some() => frame,
                _ => specified_height(own, frame).unwrap_or(natural),
            };
            let min = if own.min_height == Length::Auto && !own.clips {
                natural
            } else {
                frame
            };
            items.push(FlexItem {
                node,
                margin,
                basis,
                frame,
                min: limit_height(own, frame, min),
                max: limit_height(own, frame, f32::INFINITY),
                size: 0.0,
                is_frozen: false,
            });
            spaces.push((space, natural, align));
        }

        let gap = style.gap.0;
        let sum: f32 = items
            .iter()
            .map(|i| i.limit(i.basis) + i.margin_sum(true))
            .sum();
        let content = sum + gap * items.len().saturating_sub(1) as f32;
        let free = distribute(&mut items, height.unwrap_or(content), gap, true);
        let positions = positions(&items, style.justify, free, gap, true);
        let mut placed = Placed {
            height: content,
            ..Placed::default()
        };
        for ((item, (mut space, natural, align)), y) in items.iter().zip(spaces).zip(positions) {
            if item.size != natural {
                space.height = Some(item.size);
            }
            let fragment = self.layout(item.node, space);
            let margins = item.margin.left.unwrap_or(0.0) + item.margin.right.unwrap_or(0.0);
            let free = width - fragment.width - margins;
            let x = across(align, item.margin.left, item.margin.right, free);
            placed.children.push((Point::new(x, y), fragment));
        }
        placed
    }
}

/// Sets the size of every item so that together they fill the space, as far as their
/// limits allow. Returns what is left, which is negative if they are too large.
fn distribute(items: &mut [FlexItem], available: f32, gap: f32, is_column: bool) -> f32 {
    let gaps = gap * items.len().saturating_sub(1) as f32;
    let margins: f32 = items.iter().map(|item| item.margin_sum(is_column)).sum();
    let available = available - gaps - margins;
    let wanted: f32 = items.iter().map(|item| item.limit(item.basis)).sum();
    let grows = wanted < available;
    let factor = |item: &FlexItem| {
        let style = &item.node.style;
        if grows {
            style.grow
        } else {
            // Large items shrink more, so that small ones do not vanish.
            style.shrink * (item.basis - item.frame).max(0.0)
        }
    };
    for item in items.iter_mut() {
        item.size = item.limit(item.basis);
        // It cannot move in this direction.
        let is_beyond = if grows {
            item.basis > item.size
        } else {
            item.basis < item.size
        };
        item.is_frozen = factor(item) == 0.0 || is_beyond;
    }
    // Items that reach a limit get exactly that, and the others share what is left.
    // Every round freezes at least one.
    while items.iter().any(|item| !item.is_frozen) {
        let taken = |i: &FlexItem| if i.is_frozen { i.size } else { i.basis };
        let mut free = available - items.iter().map(taken).sum::<f32>();
        let loose = || items.iter().filter(|item| !item.is_frozen);
        let factors: f32 = loose().map(factor).sum();
        // Factors below 1 in total only use that part of the space.
        let plain: f32 = loose()
            .map(|i| {
                if grows {
                    i.node.style.grow
                } else {
                    i.node.style.shrink
                }
            })
            .sum();
        free *= plain.min(1.0);
        let target = |item: &FlexItem| item.basis + free * factor(item) / factors;
        let excess: f32 = loose()
            .map(|item| item.limit(target(item)) - target(item))
            .sum();
        for item in items.iter_mut().filter(|item| !item.is_frozen) {
            let target = item.basis + free * factor(item) / factors;
            item.size = item.limit(target);
            item.is_frozen = match excess {
                _ if excess > 0.0 => item.size > target,
                _ if excess < 0.0 => item.size < target,
                _ => true,
            };
        }
        // Rounding can hide the item that caused a tiny excess.
        if excess.abs() < 1e-3 {
            break;
        }
    }
    available - items.iter().map(|item| item.size).sum::<f32>()
}

/// Where each item starts along the main axis.
fn positions(
    items: &[FlexItem],
    justify: Justify,
    free: f32,
    gap: f32,
    is_column: bool,
) -> Vec<f32> {
    // Margins that are `auto` come before everything else.
    let sides = items.iter().map(|item| item.main_margins(is_column));
    let autos = sides.map(|(a, b)| u8::from(a.is_none()) + u8::from(b.is_none()));
    let autos: f32 = autos.map(f32::from).sum();
    let auto = if autos > 0.0 {
        free.max(0.0) / autos
    } else {
        0.0
    };
    let free = if autos > 0.0 { free.min(0.0) } else { free };

    let count = items.len() as f32;
    let (start, between) = match justify {
        Justify::Start => (0.0, 0.0),
        Justify::Center => (free / 2.0, 0.0),
        Justify::End => (free, 0.0),
        // These start at the beginning if there is not enough space.
        _ if free <= 0.0 => (0.0, 0.0),
        Justify::SpaceBetween if count > 1.0 => (0.0, free / (count - 1.0)),
        Justify::SpaceBetween => (0.0, 0.0),
        Justify::SpaceAround => (free / count / 2.0, free / count),
        Justify::SpaceEvenly => (free / (count + 1.0), free / (count + 1.0)),
    };
    let mut at = start;
    let mut result = Vec::with_capacity(items.len());
    for item in items {
        let (before, after) = item.main_margins(is_column);
        at += before.unwrap_or(auto);
        result.push(at);
        at += item.size + after.unwrap_or(auto) + gap + between;
    }
    result
}

/// Where an item starts across the main axis.
fn across(align: Align, before: Option<f32>, after: Option<f32>, free: f32) -> f32 {
    match (before, after) {
        (None, None) => (free / 2.0).max(0.0),
        (None, Some(_)) => free.max(0.0),
        (Some(before), None) => before,
        (Some(before), Some(_)) => {
            before
                + match align {
                    Align::Stretch | Align::Start => 0.0,
                    Align::Center => free / 2.0,
                    Align::End => free,
                }
        }
    }
}
