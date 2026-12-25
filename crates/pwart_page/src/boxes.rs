//! From elements to boxes. The trees differ: hidden elements have no box, inline elements
//! are only marks within text, and text next to blocks gets a box of its own.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use pwart::Image;

use crate::{
    html::{Document, NodeContent, NodeId, ROOT},
    layout::{Fragment, Space},
    style::{Display, ListMarker, Style, Wrap},
};

pub struct BoxNode {
    pub style: Rc<Style>,
    pub content: Content,
    pub marker: Option<Marker>,
    /// Flexbox asks for the size of the same box again and again. Without remembering
    /// the answers, time doubles with every level of nesting.
    pub layouts: RefCell<Vec<(Space, Rc<Fragment>)>>,
    pub content_widths: Cell<Option<(f32, f32)>>,
}

pub enum Content {
    /// One below the other.
    Blocks(Vec<BoxNode>),
    /// Text in lines.
    Inline(Vec<Item>),
    Flex(Vec<BoxNode>),
    Image(Image),
}

pub enum Item {
    Text(String, Rc<Style>),
    /// Start and end of an inline element.
    Open(Rc<Style>),
    Close(Rc<Style>),
    /// `<br>`
    Break,
    /// Something that is not text, but in a line with it.
    Box(BoxNode),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Marker {
    Disc,
    Circle,
    Number(usize),
}

impl BoxNode {
    fn new(style: Rc<Style>, content: Content) -> Self {
        Self {
            style,
            content,
            marker: None,
            layouts: RefCell::default(),
            content_widths: Cell::new(None),
        }
    }
}

/// `load` gets the `src` of images.
pub fn build(
    document: &Document,
    styles: &[Rc<Style>],
    load: &dyn Fn(&str) -> Option<Image>,
) -> BoxNode {
    // Children come after their parents in the list.
    let mut has_block = vec![false; document.nodes.len()];
    for (id, node) in document.nodes.iter().enumerate().rev() {
        has_block[id] = node.children.iter().any(|child| {
            let is_element = document.element(*child).is_some();
            is_element
                && match styles[*child].display {
                    Display::None | Display::InlineBlock | Display::InlineFlex => false,
                    Display::Inline => has_block[*child],
                    _ => true,
                }
        });
    }
    let builder = Builder {
        document,
        styles,
        load,
        has_block,
    };
    builder.element(ROOT)
}

struct Builder<'d> {
    document: &'d Document,
    styles: &'d [Rc<Style>],
    load: &'d dyn Fn(&str) -> Option<Image>,
    /// Whether a block is inside, not counting those within inline blocks.
    has_block: Vec<bool>,
}

impl Builder<'_> {
    fn element(&self, id: NodeId) -> BoxNode {
        let style = self.styles[id].clone();
        if let Some(image) = self.image(id) {
            return BoxNode::new(style, Content::Image(image));
        }
        let content = match style.display {
            Display::Flex | Display::InlineFlex => {
                Content::Flex(self.mixed(id, |child| self.is_shown(child)))
            }
            _ if self.has_block[id] => {
                Content::Blocks(self.mixed(id, |child| self.is_block(child)))
            }
            _ => {
                let mut items = Vec::new();
                self.inside(id, &mut items);
                Content::Inline(collapse(items))
            }
        };
        let mut node = BoxNode::new(style, content);
        node.marker = self.marker(id);
        node
    }

    /// Children that are boxes by themselves, and boxes for everything between them.
    fn mixed(&self, id: NodeId, is_box: impl Fn(NodeId) -> bool) -> Vec<BoxNode> {
        let mut boxes = Vec::new();
        let mut items = Vec::new();
        let style = Rc::new(self.styles[id].inherited(Display::Block));
        let finish = |items: &mut Vec<Item>, boxes: &mut Vec<BoxNode>| {
            let items = collapse(std::mem::take(items));
            if !items.is_empty() {
                boxes.push(BoxNode::new(style.clone(), Content::Inline(items)));
            }
        };
        for child in &self.document.nodes[id].children {
            if is_box(*child) {
                finish(&mut items, &mut boxes);
                boxes.push(self.element(*child));
            } else {
                self.inline(*child, &mut items);
            }
        }
        finish(&mut items, &mut boxes);
        boxes
    }

    fn is_shown(&self, id: NodeId) -> bool {
        self.document.element(id).is_some() && self.styles[id].display != Display::None
    }

    fn is_block(&self, id: NodeId) -> bool {
        // An inline element with a block inside becomes one itself. In CSS, only the part
        // with the block does.
        let display = self.styles[id].display;
        self.is_shown(id)
            && (!display.is_inline() || (display == Display::Inline && self.has_block[id]))
    }

    fn inside(&self, id: NodeId, items: &mut Vec<Item>) {
        for child in &self.document.nodes[id].children {
            self.inline(*child, items);
        }
    }

    fn inline(&self, id: NodeId, items: &mut Vec<Item>) {
        let style = &self.styles[id];
        let element = match &self.document.nodes[id].content {
            NodeContent::Text(text) => {
                items.push(Item::Text(text.clone(), style.clone()));
                return;
            }
            NodeContent::Element(element) => element,
        };
        match style.display {
            Display::None => {}
            _ if element.tag == "br" => items.push(Item::Break),
            Display::Inline if self.image(id).is_none() => {
                items.push(Item::Open(style.clone()));
                if element.tag == "img" {
                    let text = element.attribute("alt").unwrap_or_default();
                    items.push(Item::Text(text.to_string(), style.clone()));
                }
                self.inside(id, items);
                items.push(Item::Close(style.clone()));
            }
            _ => items.push(Item::Box(self.element(id))),
        }
    }

    fn image(&self, id: NodeId) -> Option<Image> {
        let element = self.document.element(id).filter(|e| e.tag == "img")?;
        (self.load)(element.attribute("src")?)
    }

    fn marker(&self, id: NodeId) -> Option<Marker> {
        let style = &self.styles[id];
        if style.display != Display::ListItem {
            return None;
        }
        match style.list_marker {
            ListMarker::None => None,
            ListMarker::Disc => Some(Marker::Disc),
            ListMarker::Circle => Some(Marker::Circle),
            ListMarker::Decimal => {
                let siblings = &self.document.nodes[self.document.nodes[id].parent?].children;
                let before = siblings.iter().take_while(|sibling| **sibling <= id);
                let is_item = |id: &&NodeId| {
                    let is_element = self.document.element(**id).is_some();
                    is_element && self.styles[**id].display == Display::ListItem
                };
                Some(Marker::Number(before.filter(is_item).count()))
            }
        }
    }
}

/// Turns every sequence of spaces and line breaks into one space, across elements. The
/// result is empty if nothing is left to see.
fn collapse(items: Vec<Item>) -> Vec<Item> {
    let mut result = Vec::with_capacity(items.len());
    // Spaces at the start vanish too.
    let mut after_space = true;
    let mut is_visible = false;
    for item in items {
        match item {
            Item::Text(text, style) if style.wrap == Wrap::Preserve => {
                for (index, line) in text.split('\n').enumerate() {
                    if index > 0 {
                        result.push(Item::Break);
                    }
                    if !line.is_empty() {
                        // Close enough to stops at every eighth letter.
                        let line = line.replace('\t', "        ").replace('\r', "");
                        result.push(Item::Text(line, style.clone()));
                    }
                }
                after_space = false;
                is_visible |= !text.is_empty();
            }
            Item::Text(text, style) => {
                let mut collapsed = String::with_capacity(text.len());
                for c in text.chars() {
                    let is_space = c.is_ascii_whitespace();
                    if !is_space {
                        collapsed.push(c);
                        is_visible = true;
                    } else if !after_space {
                        collapsed.push(' ');
                    }
                    after_space = is_space;
                }
                if !collapsed.is_empty() {
                    result.push(Item::Text(collapsed, style));
                }
            }
            Item::Break | Item::Box(_) => {
                after_space = matches!(item, Item::Break);
                is_visible = true;
                result.push(item);
            }
            Item::Open(ref style) | Item::Close(ref style) => {
                is_visible |= style.border_width.left + style.border_width.right > 0.0;
                result.push(item);
            }
        }
    }
    if is_visible { result } else { Vec::new() }
}
