//! Text in lines: where to break them, and where everything in them goes.

use std::rc::Rc;

use pwart::{Point, Rect};

use crate::{
    boxes::{BoxNode, Item},
    layout::{Fragment, Layout, Space, frame},
    style::{Decoration, Sides, Style, TextAlign, Wrap},
    text::{Extent, Word},
};

/// All positions are relative to the top left corner of the first line.
#[derive(Debug, Default)]
pub struct Lines {
    /// Backgrounds of inline elements, one for each line that they are on.
    pub spans: Vec<(Rect, Rc<Style>)>,
    /// With the start of their baselines.
    pub words: Vec<(Point, Rc<Word>, Rc<Style>)>,
    /// Lines below or through text.
    pub decorations: Vec<(Rect, Rc<Style>)>,
    pub boxes: Vec<(Point, Rc<Fragment>)>,
    pub height: f32,
    /// Of the first and the last line.
    pub baselines: Option<(f32, f32)>,
}

/// The smallest thing that has a place in a line.
enum Atom<'b> {
    Word(Rc<Word>, &'b Rc<Style>),
    Open(&'b Rc<Style>),
    Close(&'b Rc<Style>),
    Box(&'b BoxNode, Sides<f32>),
}

/// Fills lines one after another. What must stay together is collected first, because
/// `<b>one</b>,` consists of two words that no line break can separate.
struct Breaker<'b> {
    limit: f32,
    lines: Vec<Line<'b>>,
    line: Line<'b>,
    /// Not in the line yet.
    unit: Line<'b>,
    /// Vanishes if a line ends here.
    space: Option<(Atom<'b>, f32)>,
}

#[derive(Default)]
struct Line<'b> {
    /// With their widths.
    atoms: Vec<(Atom<'b>, f32)>,
    width: f32,
    /// Whether there is more than marks of inline elements.
    has_content: bool,
}

impl<'b> Line<'b> {
    fn push(&mut self, atom: Atom<'b>, width: f32) {
        self.has_content |= width != 0.0 || matches!(atom, Atom::Word(..) | Atom::Box(..));
        self.atoms.push((atom, width));
        self.width += width;
    }

    fn append(&mut self, other: Self) {
        self.has_content |= other.has_content;
        self.atoms.extend(other.atoms);
        self.width += other.width;
    }
}

impl<'b> Breaker<'b> {
    /// Here, a line may end.
    fn end_unit(&mut self) {
        let unit = std::mem::take(&mut self.unit);
        if !unit.has_content {
            // Marks wait for what comes next, but keep their place.
            self.unit = unit;
            return;
        }
        let space = self.space.take();
        let space_width = space.as_ref().map_or(0.0, |(_, width)| *width);
        // Widths are sums of many numbers.
        let is_too_long = self.line.width + space_width + unit.width > self.limit + 0.01;
        if is_too_long && self.line.has_content {
            self.lines.push(std::mem::take(&mut self.line));
        } else if let Some((space, width)) = space {
            self.line.push(space, width);
        }
        self.line.append(unit);
    }

    fn space(&mut self, atom: Atom<'b>, width: f32) {
        self.end_unit();
        if self.line.has_content && self.unit.atoms.is_empty() {
            self.space.get_or_insert((atom, width));
        } else if self.line.has_content {
            // After the start of an element, the space is inside of it.
            self.unit.push(atom, width);
        }
    }

    fn end_line(&mut self) {
        self.end_unit();
        self.space = None;
        let unit = std::mem::take(&mut self.unit);
        self.line.append(unit);
        self.lines.push(std::mem::take(&mut self.line));
    }

    fn finish(mut self) -> Vec<Line<'b>> {
        self.end_line();
        // Without content, it is no line.
        match self.lines.pop() {
            Some(last) if last.has_content => self.lines.push(last),
            Some(last) => {
                if let Some(line) = self.lines.last_mut() {
                    line.append(last);
                }
            }
            None => {}
        }
        self.lines
    }
}

/// Parts of a text between which a line may end, and spaces.
fn parts(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        let end = index + c.len_utf8();
        let Some(&(_, next)) = chars.peek() else {
            break;
        };
        // Between letters of one language, but not between a letter and its accent.
        let is_break = c == ' '
            || next == ' '
            || (c == '-' && next.is_alphabetic() && index > start)
            || (is_ideograph(c) && next.is_alphanumeric())
            || is_ideograph(next);
        if is_break {
            parts.push(&text[start..end]);
            start = end;
        }
    }
    if start < text.len() {
        parts.push(&text[start..]);
    }
    parts
}

/// Chinese and Japanese, which have no spaces.
fn is_ideograph(c: char) -> bool {
    matches!(u32::from(c), 0x3041..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff)
}

impl Layout<'_> {
    /// `container` is missing while the size of the container is being determined.
    fn break_lines<'b>(
        &mut self,
        items: &'b [Item],
        limit: f32,
        container: Option<f32>,
    ) -> Vec<Line<'b>> {
        let mut breaker = Breaker {
            limit,
            lines: Vec::new(),
            line: Line::default(),
            unit: Line::default(),
            space: None,
        };
        let edge = |style: &Style, side: fn(Sides<f32>) -> f32| {
            let margin = style.margin.map(|m| m.resolve(container).unwrap_or(0.0));
            side(margin) + side(frame(style, container))
        };
        for item in items {
            match item {
                Item::Text(text, style) => {
                    let parts = match style.wrap {
                        Wrap::Normal => parts(text),
                        Wrap::None | Wrap::Preserve => vec![text.as_str()],
                    };
                    for (index, part) in parts.into_iter().enumerate() {
                        let word = self.typesetter.word(part, style);
                        let advance = word.advance;
                        let atom = Atom::Word(word, style);
                        if part == " " && style.wrap == Wrap::Normal {
                            breaker.space(atom, advance);
                            continue;
                        }
                        if index > 0 {
                            breaker.end_unit();
                        }
                        breaker.unit.push(atom, advance);
                    }
                }
                Item::Open(style) => {
                    let width = edge(style, |sides| sides.left);
                    breaker.unit.push(Atom::Open(style), width);
                }
                Item::Close(style) => {
                    let width = edge(style, |sides| sides.right);
                    breaker.unit.push(Atom::Close(style), width);
                }
                Item::Break => breaker.end_line(),
                Item::Box(node) => {
                    let margin = node.style.margin;
                    let margin = margin.map(|m| m.resolve(container).unwrap_or(0.0));
                    let margins = margin.left + margin.right;
                    let width = self.fitting_width(node, container, limit - margins);
                    breaker.end_unit();
                    breaker.unit.push(Atom::Box(node, margin), width + margins);
                    breaker.end_unit();
                }
            }
        }
        breaker.finish()
    }

    pub fn longest_line(&mut self, items: &[Item], limit: f32) -> f32 {
        let lines = self.break_lines(items, limit, None);
        lines.iter().map(|line| line.width).fold(0.0, f32::max)
    }

    /// `style` is that of the block around the text.
    pub fn lines(&mut self, items: &[Item], style: &Style, width: f32) -> Lines {
        let mut result = Lines::default();
        // Elements that go on in the next line.
        let mut open: Vec<&Rc<Style>> = Vec::new();
        for line in self.break_lines(items, width, Some(width)) {
            let free = (width - line.width).max(0.0);
            let x = match style.text_align {
                TextAlign::Left => 0.0,
                TextAlign::Center => free / 2.0,
                TextAlign::Right => free,
            };
            self.place_line(&line, style, x, width, &mut open, &mut result);
        }
        result
    }

    fn place_line<'b>(
        &mut self,
        line: &Line<'b>,
        style: &Style,
        mut x: f32,
        width: f32,
        open: &mut Vec<&'b Rc<Style>>,
        result: &mut Lines,
    ) {
        // First the height, because everything stands on the same baseline.
        let mut extent = self.typesetter.line_extent(style);
        for style in open.iter() {
            extent = extent.union(self.typesetter.line_extent(style));
        }
        let mut fragments = Vec::new();
        for (atom, atom_width) in &line.atoms {
            match atom {
                Atom::Open(style) => extent = extent.union(self.typesetter.line_extent(style)),
                Atom::Box(node, margin) => {
                    let space = Space {
                        width: atom_width - margin.left - margin.right,
                        height: None,
                        container: width,
                        keeps_margins: true,
                    };
                    let fragment = self.layout(node, space);
                    // Boxes stand on the baseline of their last line, or else on their
                    // lower margin.
                    let baseline = fragment.baselines.filter(|_| !node.style.clips);
                    let above = baseline.map_or(fragment.height + margin.bottom, |b| b.1);
                    extent = extent.union(Extent {
                        above: above + margin.top,
                        below: fragment.height + margin.bottom - above,
                    });
                    fragments.push((fragment, above));
                }
                Atom::Word(..) | Atom::Close(_) => {}
            }
        }
        let baseline = result.height + extent.above;
        result.height += extent.above + extent.below;
        let first = result.baselines.map_or(baseline, |(first, _)| first);
        result.baselines = Some((first, baseline));

        // Indices of spans that have not ended yet.
        let mut spans = Vec::new();
        for style in open.iter() {
            spans.push(result.spans.len());
            let rect = self.span_rect(style, x, baseline, width);
            result.spans.push((rect, (*style).clone()));
        }
        let mut fragments = fragments.into_iter();
        for (atom, atom_width) in &line.atoms {
            match atom {
                Atom::Word(word, style) => {
                    let position = Point::new(x, baseline);
                    result
                        .words
                        .push((position, word.clone(), (*style).clone()));
                    self.decorate(style, x, *atom_width, baseline, result);
                }
                Atom::Open(style) => {
                    open.push(style);
                    spans.push(result.spans.len());
                    let margin = style.margin.left.resolve(Some(width)).unwrap_or(0.0);
                    let rect = self.span_rect(style, x + margin, baseline, width);
                    result.spans.push((rect, (*style).clone()));
                }
                Atom::Close(style) => {
                    open.pop();
                    let margin = style.margin.right.resolve(Some(width)).unwrap_or(0.0);
                    if let Some(index) = spans.pop() {
                        result.spans[index].0.right = x + atom_width - margin;
                    }
                }
                Atom::Box(_, margin) => {
                    if let Some((fragment, above)) = fragments.next() {
                        let position = Point::new(x + margin.left, baseline - above);
                        result.boxes.push((position, fragment));
                    }
                }
            }
            x += atom_width;
        }
        for index in spans {
            result.spans[index].0.right = x;
        }
    }

    /// Around the letters, whatever the height of the line is. The right side is not
    /// known yet.
    fn span_rect(&mut self, style: &Style, x: f32, baseline: f32, container: f32) -> Rect {
        let metrics = self.typesetter.metrics(style);
        let frame = frame(style, Some(container));
        let top = baseline - metrics.ascent - frame.top;
        Rect::from_ltrb(x, top, x, baseline + metrics.descent + frame.bottom)
    }

    fn decorate(
        &mut self,
        style: &Rc<Style>,
        x: f32,
        width: f32,
        baseline: f32,
        result: &mut Lines,
    ) {
        let thickness = (style.font_size / 10.0).max(1.0);
        let top = match style.decoration {
            Decoration::None => return,
            Decoration::Underline => baseline + (thickness / 2.0).ceil().max(1.0),
            Decoration::LineThrough => {
                let ascent = self.typesetter.metrics(style).ascent;
                baseline - ascent / 3.0 - thickness / 2.0
            }
        };
        // One line for several words, or there would be seams between them.
        if let Some((rect, last)) = result.decorations.last_mut()
            && Rc::ptr_eq(last, style)
            && rect.top == top
            && (rect.right - x).abs() < 0.01
        {
            rect.right = x + width;
            return;
        }
        let rect = Rect::from_xywh(x, top, width, thickness);
        result.decorations.push((rect, style.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_can_end_between_parts() {
        assert_eq!(parts("one two"), ["one", " ", "two"]);
        assert_eq!(parts(" a "), [" ", "a", " "]);
        assert_eq!(parts("well-known -5"), ["well-", "known", " ", "-5"]);
        assert_eq!(parts("日本go。"), ["日", "本", "go。"]);
        assert_eq!(parts("a\u{a0}b"), ["a\u{a0}b"]);
        assert!(parts("").is_empty());
    }
}
