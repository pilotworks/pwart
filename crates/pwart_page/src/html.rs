//! From the text of an HTML file to a tree. Follows how browsers repair the most common
//! mistakes, such as a missing `</p>` or `</li>`, but not the whole standard.

use std::iter::successors;

/// Index into [`Document::nodes`].
pub type NodeId = usize;

/// All nodes in one list. Trees of `Rc` would need weak pointers to parents, and deep ones
/// overflow the stack when they are dropped.
#[derive(Debug)]
pub struct Document {
    pub nodes: Vec<Node>,
}

#[derive(Debug)]
pub struct Node {
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub content: NodeContent,
}

#[derive(Debug)]
pub enum NodeContent {
    Text(String),
    Element(Element),
}

#[derive(Debug, Default)]
pub struct Element {
    /// In lower case.
    pub tag: String,
    pub attributes: Vec<(String, String)>,
}

impl Element {
    pub fn attribute(&self, name: &str) -> Option<&str> {
        let mut found = self.attributes.iter().filter(|(n, _)| n == name);
        found.next().map(|(_, value)| value.as_str())
    }
}

/// `<html>` is always the first node.
pub const ROOT: NodeId = 0;

/// Deeper elements become siblings, as in browsers. Later steps can then use recursion.
const MAX_DEPTH: usize = 200;

/// Have no content, and no end tag.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];
/// Belong into `<head>` if they come first.
const IN_HEAD: &[&str] = &["base", "link", "meta", "script", "style", "title"];
/// Their content is not HTML.
const RAW_TEXT: &[&str] = &["script", "style", "textarea", "title"];
/// End a paragraph that is still open.
const ENDS_PARAGRAPH: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "div",
    "dl",
    "fieldset",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "ul",
];

impl Document {
    pub fn parse(source: &str) -> Self {
        let mut parser = Parser {
            rest: source,
            document: Self { nodes: Vec::new() },
            open: Vec::new(),
            body: None,
        };
        let html = parser.add(None, NodeContent::Element(element("html")));
        let head = parser.add(Some(html), NodeContent::Element(element("head")));
        parser.open = vec![html, head];
        parser.run();
        parser.body();
        parser.document
    }

    pub fn element(&self, id: NodeId) -> Option<&Element> {
        match &self.nodes[id].content {
            NodeContent::Element(element) => Some(element),
            NodeContent::Text(_) => None,
        }
    }

    /// The parent, its parent, and so on.
    pub fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> {
        successors(self.nodes[id].parent, |id| self.nodes[*id].parent)
    }

    /// The text directly in every element with this tag.
    pub fn texts_in(&self, tag: &str) -> impl Iterator<Item = &str> {
        let is_match = move |node: &Node| {
            let parent = node.parent.and_then(|id| self.element(id));
            parent.is_some_and(|e| e.tag == tag)
        };
        let nodes = self.nodes.iter().filter(move |node| is_match(node));
        nodes.filter_map(|node| match &node.content {
            NodeContent::Text(text) => Some(text.as_str()),
            NodeContent::Element(_) => None,
        })
    }
}

fn element(tag: &str) -> Element {
    Element {
        tag: tag.to_string(),
        attributes: Vec::new(),
    }
}

struct Parser<'s> {
    rest: &'s str,
    document: Document,
    /// Elements that have not ended yet, from the outside to the inside. Never empty.
    open: Vec<NodeId>,
    body: Option<NodeId>,
}

impl<'s> Parser<'s> {
    fn run(&mut self) {
        while !self.rest.is_empty() {
            if let Some(rest) = self.rest.strip_prefix("<!--") {
                self.rest = rest;
                self.take_past("-->");
            } else if self.rest.starts_with("<!") || self.rest.starts_with("<?") {
                self.take_past(">");
            } else if let Some(rest) = self.rest.strip_prefix("</") {
                self.rest = rest;
                let tag = self.take_past(">").trim().to_ascii_lowercase();
                self.end(&tag);
            } else if self.rest.starts_with('<')
                && self.rest[1..].starts_with(|c: char| c.is_ascii_alphabetic())
            {
                self.rest = &self.rest[1..];
                self.start_tag();
            } else {
                // A single `<` is text.
                let mut following = self.rest.char_indices().skip(1);
                let next = following.find(|(_, c)| *c == '<');
                let length = next.map_or(self.rest.len(), |(i, _)| i);
                let text = self.take(length);
                self.text(decode_entities(text));
            }
        }
    }

    fn take(&mut self, length: usize) -> &'s str {
        let (taken, rest) = self.rest.split_at(length);
        self.rest = rest;
        taken
    }

    /// What is before `end`, which is skipped. Everything if it does not occur.
    fn take_past(&mut self, end: &str) -> &'s str {
        let length = self.rest.find(end).unwrap_or(self.rest.len());
        let taken = self.take(length);
        self.rest = self.rest.strip_prefix(end).unwrap_or(self.rest);
        taken
    }

    fn take_while(&mut self, f: impl Fn(char) -> bool) -> &'s str {
        let length = self.rest.find(|c| !f(c)).unwrap_or(self.rest.len());
        self.take(length)
    }

    fn start_tag(&mut self) {
        let ends_name = |c: char| c.is_ascii_whitespace() || c == '>' || c == '/';
        let tag = self.take_while(|c| !ends_name(c)).to_ascii_lowercase();
        let mut attributes: Vec<(String, String)> = Vec::new();
        loop {
            self.take_while(|c| c.is_ascii_whitespace() || c == '/');
            if self.rest.is_empty() {
                break;
            }
            if self.rest.starts_with('>') {
                self.take(1);
                break;
            }
            // At least one character, so that this always ends.
            let first = self.rest.chars().next().map_or(0, char::len_utf8);
            let name_end = self.rest[first..].find(|c| ends_name(c) || c == '=');
            let name = self.take(name_end.map_or(self.rest.len(), |i| i + first));
            self.take_while(|c| c.is_ascii_whitespace());
            let mut value = "";
            if self.rest.starts_with('=') {
                self.take(1);
                self.take_while(|c| c.is_ascii_whitespace());
                value = match self.rest.chars().next() {
                    Some(quote @ ('"' | '\'')) => {
                        self.take(1);
                        self.take_past(if quote == '"' { "\"" } else { "'" })
                    }
                    _ => self.take_while(|c| !c.is_ascii_whitespace() && c != '>'),
                };
            }
            let name = name.to_ascii_lowercase();
            if !attributes.iter().any(|(n, _)| *n == name) {
                attributes.push((name, decode_entities(value)));
            }
        }
        self.start(Element { tag, attributes });
    }

    fn start(&mut self, element: Element) {
        let tag = element.tag.clone();
        let tag = tag.as_str();
        match tag {
            // They exist already, and only get attributes.
            "html" | "body" => {
                let id = if tag == "html" { ROOT } else { self.body() };
                if let NodeContent::Element(existing) = &mut self.document.nodes[id].content {
                    existing.attributes.extend(element.attributes);
                }
                return;
            }
            "head" => return,
            _ if self.body.is_none() && IN_HEAD.contains(&tag) => {}
            _ => {
                self.body();
            }
        }
        if ENDS_PARAGRAPH.contains(&tag) {
            self.end_implied(&["p"], &["button", "td", "th"]);
        }
        match tag {
            "li" => self.end_implied(&["li"], &["ol", "ul"]),
            "dt" | "dd" => self.end_implied(&["dt", "dd"], &["dl"]),
            "td" | "th" => self.end_implied(&["td", "th"], &["table", "tr"]),
            "tr" => self.end_implied(&["tr"], &["table"]),
            "option" => self.end_implied(&["option"], &["select"]),
            _ => {}
        }
        let id = self.add(self.open.last().copied(), NodeContent::Element(element));
        if VOID.contains(&tag) {
            return;
        }
        if RAW_TEXT.contains(&tag) {
            let text = self.raw_text(tag);
            // Titles and text areas have entities, scripts and styles do not.
            let text = match tag {
                "title" | "textarea" => decode_entities(text),
                _ => text.to_string(),
            };
            self.add(Some(id), NodeContent::Text(text));
        } else if self.open.len() < MAX_DEPTH {
            self.open.push(id);
        }
        if tag == "pre" {
            // So that the text can begin on a line of its own.
            self.rest = self.rest.strip_prefix('\n').unwrap_or(self.rest);
        }
    }

    /// Everything up to the end tag, which is skipped.
    fn raw_text(&mut self, tag: &str) -> &'s str {
        let bytes = self.rest.as_bytes();
        let is_end = |i: &usize| {
            let name = bytes.get(i + 2..i + 2 + tag.len());
            bytes[*i..].starts_with(b"</")
                && name.is_some_and(|n| n.eq_ignore_ascii_case(tag.as_bytes()))
        };
        let end = (0..bytes.len()).find(is_end).unwrap_or(bytes.len());
        let text = self.take(end);
        self.take_past(">");
        text
    }

    /// Ends the innermost of `tags`, unless one of `limits` is further inside.
    fn end_implied(&mut self, tags: &[&str], limits: &[&str]) {
        for index in (2..self.open.len()).rev() {
            let tag = self.tag_of(index);
            if tags.contains(&tag) {
                self.open.truncate(index);
                return;
            }
            if limits.contains(&tag) {
                return;
            }
        }
    }

    fn end(&mut self, tag: &str) {
        // `<html>` and `<head>` or `<body>` stay open for whatever follows.
        let index = (2..self.open.len()).rev().find(|i| self.tag_of(*i) == tag);
        if let Some(index) = index {
            self.open.truncate(index);
        }
    }

    fn tag_of(&self, index: usize) -> &str {
        let element = self.document.element(self.open[index]);
        element.map_or("", |e| e.tag.as_str())
    }

    fn text(&mut self, text: String) {
        if self.body.is_none() && text.trim().is_empty() {
            return;
        }
        self.body();
        self.add(self.open.last().copied(), NodeContent::Text(text));
    }

    /// Ends the head when this is called first.
    fn body(&mut self) -> NodeId {
        if let Some(body) = self.body {
            return body;
        }
        let body = self.add(Some(ROOT), NodeContent::Element(element("body")));
        self.body = Some(body);
        self.open = vec![ROOT, body];
        body
    }

    fn add(&mut self, parent: Option<NodeId>, content: NodeContent) -> NodeId {
        let id = self.document.nodes.len();
        self.document.nodes.push(Node {
            parent,
            children: Vec::new(),
            content,
        });
        if let Some(parent) = parent {
            self.document.nodes[parent].children.push(id);
        }
        id
    }
}

/// `&amp;`, `&#38;`, `&#x26;`. Unknown ones stay as they are.
fn decode_entities(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        result.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        match end.and_then(|end| Some((end, entity(&rest[1..end])?))) {
            Some((end, c)) => {
                result.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                result.push('&');
                rest = &rest[1..];
            }
        }
    }
    result + rest
}

fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        return char::from_u32(code.ok()?);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "bull" => '•',
        "middot" => '·',
        "times" => '×',
        "deg" => '°',
        "euro" => '€',
        "larr" => '←',
        "rarr" => '→',
        "uarr" => '↑',
        "darr" => '↓',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `div(p('text') p())`
    fn outline(document: &Document, id: NodeId) -> String {
        match &document.nodes[id].content {
            NodeContent::Text(text) => format!("'{text}'"),
            NodeContent::Element(element) => {
                let children = document.nodes[id].children.iter();
                let children: Vec<_> = children.map(|c| outline(document, *c)).collect();
                format!("{}({})", element.tag, children.join(" "))
            }
        }
    }

    fn body(source: &str) -> String {
        let document = Document::parse(source);
        let body = *document.nodes[ROOT].children.last().unwrap();
        outline(&document, body)
    }

    #[test]
    fn missing_tags_are_added() {
        let document = Document::parse("<!doctype html><title>A &amp; b</title><p>text");
        assert_eq!(
            outline(&document, ROOT),
            "html(head(title('A & b')) body(p('text')))"
        );
        assert_eq!(body("<p>a<p>b<div>c</div>"), "body(p('a') p('b') div('c'))");
        assert_eq!(
            body("<ul><li>a<ul><li>b</ul><li>c</ul>"),
            "body(ul(li('a' ul(li('b'))) li('c')))"
        );
        assert_eq!(body("<b>a</i></b>c"), "body(b('a') 'c')");
        assert_eq!(body(""), "body()");
    }

    #[test]
    fn attributes_can_be_written_in_many_ways() {
        let document = Document::parse("<a HREF=x.html class='a b' title=\"&lt;1>\" hidden/>t</a>");
        let a = document.nodes.iter().find_map(|n| match &n.content {
            NodeContent::Element(e) if e.tag == "a" => Some(e),
            _ => None,
        });
        let a = a.unwrap();
        assert_eq!(a.attribute("href"), Some("x.html"));
        assert_eq!(a.attribute("class"), Some("a b"));
        assert_eq!(a.attribute("title"), Some("<1>"));
        assert_eq!(a.attribute("hidden"), Some(""));
        assert_eq!(a.attribute("id"), None);
    }

    #[test]
    fn styles_and_comments_are_no_text() {
        let source = "<style>a > b { content: '</p>' }</STYLE><!-- <p> -->1 < 2 &unknown; &#x111;";
        assert_eq!(body(source), "body('1 ' '< 2 &unknown; đ')");
        let document = Document::parse(source);
        let styles: Vec<_> = document.texts_in("style").collect();
        assert_eq!(styles, ["a > b { content: '</p>' }"]);
    }
}
