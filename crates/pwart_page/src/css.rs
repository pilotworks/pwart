//! From the text of a style sheet to rules, and which elements they are for. What the
//! declarations mean is up to `style.rs`.

use crate::html::{Document, NodeId};

#[derive(Debug, PartialEq)]
pub struct Rule {
    pub selector: Selector,
    /// Shared by all selectors in front of the same braces.
    pub declarations: std::rc::Rc<Vec<Declaration>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    /// In lower case.
    pub name: String,
    pub value: String,
    pub is_important: bool,
}

/// `main > .card p`: the last part has to match the element, the others its ancestors.
#[derive(Debug, PartialEq)]
pub struct Selector {
    parts: Vec<Compound>,
}

/// Conditions for a single element, such as `a.button:first-child`.
#[derive(Debug, Default, PartialEq)]
struct Compound {
    /// Whether the part before is for the parent (`>`), instead of any ancestor.
    is_child: bool,
    conditions: Vec<Condition>,
}

#[derive(Debug, PartialEq)]
enum Condition {
    Tag(String),
    Id(String),
    Class(String),
    Attribute(String, Option<String>),
    /// Every `step`-th child, beginning with number `first`. Children count from 1.
    Child {
        step: i32,
        first: i32,
    },
    LastChild,
    Root,
}

/// Ids, then classes and the like, then tags. Greater wins.
pub type Specificity = (usize, usize, usize);

/// Skips what it does not understand, as browsers do. Rules in `@media` and other
/// at-rules are among that.
pub fn parse(source: &str) -> Vec<Rule> {
    let source = without_comments(source);
    let mut rest = source.as_str();
    let mut rules = Vec::new();
    while let Some(open) = rest.find(['{', ';']) {
        let prelude = rest[..open].trim();
        if rest.as_bytes()[open] == b';' {
            // `@import "x.css";`
            rest = &rest[open + 1..];
            continue;
        }
        let (block, after) = split_block(&rest[open + 1..]);
        rest = after;
        if prelude.starts_with('@') {
            continue;
        }
        // One bad selector makes the whole rule invalid.
        let selectors: Option<Vec<_>> = prelude.split(',').map(Selector::parse).collect();
        let declarations = std::rc::Rc::new(parse_declarations(block));
        for selector in selectors.unwrap_or_default() {
            rules.push(Rule {
                selector,
                declarations: declarations.clone(),
            });
        }
    }
    rules
}

fn without_comments(source: &str) -> String {
    let mut result = String::with_capacity(source.len());
    let mut rest = source;
    while let Some((before, comment)) = rest.split_once("/*") {
        result.push_str(before);
        rest = comment.split_once("*/").map_or("", |(_, after)| after);
    }
    result + rest
}

/// Up to the brace that belongs to one that was just opened, and what is after it.
fn split_block(source: &str) -> (&str, &str) {
    let mut depth = 0;
    for (index, c) in source.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => return (&source[..index], &source[index + 1..]),
            '}' => depth -= 1,
            _ => {}
        }
    }
    (source, "")
}

/// Also for the attribute `style`.
pub fn parse_declarations(source: &str) -> Vec<Declaration> {
    let parse = |text: &str| {
        let (name, value) = text.split_once(':')?;
        let value = value.trim();
        let important = value.strip_suffix("important").map(str::trim_end);
        let important = important.and_then(|v| v.strip_suffix('!'));
        Some(Declaration {
            name: name.trim().to_ascii_lowercase(),
            value: important.unwrap_or(value).trim_end().to_string(),
            is_important: important.is_some(),
        })
    };
    split_outside(source, |c| c == ';')
        .into_iter()
        .filter_map(parse)
        .collect()
}

/// Splits text, but not within parentheses or quotes. Leaves out empty parts.
pub fn split_outside(text: &str, is_separator: impl Fn(char) -> bool) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut depth, mut quote) = (0, 0_i32, None);
    for (index, c) in text.char_indices() {
        match c {
            _ if quote == Some(c) => quote = None,
            _ if quote.is_some() => {}
            '"' | '\'' => quote = Some(c),
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth <= 0 && is_separator(c) => {
                parts.push(&text[start..index]);
                start = index + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    let parts = parts.into_iter().map(str::trim);
    parts.filter(|part| !part.is_empty()).collect()
}

impl Selector {
    fn parse(source: &str) -> Option<Self> {
        let mut parts = Vec::new();
        let mut is_child = false;
        let spaced = source.replace('>', " > ");
        for token in spaced.split_ascii_whitespace() {
            if token == ">" {
                if is_child || parts.is_empty() {
                    return None;
                }
                is_child = true;
                continue;
            }
            let conditions = parse_compound(token)?;
            parts.push(Compound {
                is_child,
                conditions,
            });
            is_child = false;
        }
        (!parts.is_empty() && !is_child).then_some(Self { parts })
    }

    pub fn specificity(&self) -> Specificity {
        let mut result = (0, 0, 0);
        for condition in self.parts.iter().flat_map(|part| &part.conditions) {
            match condition {
                Condition::Id(_) => result.0 += 1,
                Condition::Tag(_) => result.2 += 1,
                _ => result.1 += 1,
            }
        }
        result
    }

    pub fn matches(&self, document: &Document, id: NodeId) -> bool {
        match self.parts.split_last() {
            Some((last, before)) => {
                last.matches(document, id) && matches_above(before, last.is_child, document, id)
            }
            None => false,
        }
    }
}

/// Whether ancestors of an element match all of `parts`.
fn matches_above(parts: &[Compound], is_child: bool, document: &Document, id: NodeId) -> bool {
    let Some((last, before)) = parts.split_last() else {
        return true;
    };
    let limit = if is_child { 1 } else { usize::MAX };
    for ancestor in document.ancestors(id).take(limit) {
        if !last.matches(document, ancestor) {
            continue;
        }
        if matches_above(before, last.is_child, document, ancestor) {
            return true;
        }
        // If the rest does not match from here, it only can from further up when some
        // part has to be exactly at the parent.
        if !parts.iter().any(|part| part.is_child) {
            return false;
        }
    }
    false
}

impl Compound {
    fn matches(&self, document: &Document, id: NodeId) -> bool {
        self.conditions.iter().all(|c| c.matches(document, id))
    }
}

impl Condition {
    fn matches(&self, document: &Document, id: NodeId) -> bool {
        let Some(element) = document.element(id) else {
            return false;
        };
        match self {
            Self::Tag(tag) => *tag == element.tag,
            Self::Id(name) => element.attribute("id") == Some(name),
            Self::Class(name) => {
                let classes = element.attribute("class").unwrap_or_default();
                classes.split_ascii_whitespace().any(|c| c == name)
            }
            Self::Attribute(name, value) => {
                let found = element.attribute(name);
                found.is_some() && (value.is_none() || found == value.as_deref())
            }
            Self::Root => document.nodes[id].parent.is_none(),
            Self::Child { step, first } => {
                let Some(position) = position(document, id, false) else {
                    return false;
                };
                let distance = position - first;
                match step {
                    0 => distance == 0,
                    _ => distance % step == 0 && distance / step >= 0,
                }
            }
            Self::LastChild => position(document, id, true) == Some(1),
        }
    }
}

/// Number among the elements with the same parent, from the start or the end.
fn position(document: &Document, id: NodeId, from_end: bool) -> Option<i32> {
    let siblings = &document.nodes[document.nodes[id].parent?].children;
    let elements = siblings
        .iter()
        .filter(|id| document.element(**id).is_some());
    let index = if from_end {
        elements.rev().position(|e| *e == id)
    } else {
        elements.clone().position(|e| *e == id)
    };
    i32::try_from(index? + 1).ok()
}

/// `None` for everything that is not supported, such as `:hover` and `::before`.
fn parse_compound(token: &str) -> Option<Vec<Condition>> {
    let mut conditions = Vec::new();
    let mut rest = token;
    while let Some(first) = rest.chars().next() {
        match first {
            '*' => rest = &rest[1..],
            '.' => {
                let name;
                (name, rest) = split_name(&rest[1..])?;
                conditions.push(Condition::Class(name.to_string()));
            }
            '#' => {
                let name;
                (name, rest) = split_name(&rest[1..])?;
                conditions.push(Condition::Id(name.to_string()));
            }
            '[' => {
                let (inside, after) = rest[1..].split_once(']')?;
                rest = after;
                let (name, value) = match inside.split_once('=') {
                    Some((name, value)) => (name, Some(value.trim_matches(['"', '\'']).into())),
                    None => (inside, None),
                };
                let (name, "") = split_name(name)? else {
                    return None;
                };
                conditions.push(Condition::Attribute(name.to_ascii_lowercase(), value));
            }
            ':' => {
                let name;
                (name, rest) = split_name(&rest[1..])?;
                conditions.push(match name {
                    "root" => Condition::Root,
                    "first-child" => Condition::Child { step: 0, first: 1 },
                    "last-child" => Condition::LastChild,
                    "nth-child" => {
                        let (inside, after) = rest.strip_prefix('(')?.split_once(')')?;
                        rest = after;
                        parse_nth(inside)?
                    }
                    _ => return None,
                });
            }
            _ => {
                let name;
                (name, rest) = split_name(rest)?;
                conditions.push(Condition::Tag(name.to_ascii_lowercase()));
            }
        }
    }
    Some(conditions)
}

fn split_name(text: &str) -> Option<(&str, &str)> {
    let is_name = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    let end = text.find(|c| !is_name(c)).unwrap_or(text.len());
    (end > 0).then(|| text.split_at(end))
}

/// `odd`, `3`, `2n`, `2n+1`, `-n+3`. Spaces have split the selector before this.
fn parse_nth(text: &str) -> Option<Condition> {
    let (step, first) = match text {
        "odd" => (2, 1),
        "even" => (2, 0),
        _ => match text.split_once('n') {
            None => (0, text.parse().ok()?),
            Some((step, first)) => {
                let step = match step {
                    "" | "+" => 1,
                    "-" => -1,
                    _ => step.parse().ok()?,
                };
                let first = if first.is_empty() {
                    0
                } else {
                    first.parse().ok()?
                };
                (step, first)
            }
        },
    };
    // Far beyond any real page, and safe to calculate with.
    let is_sane = |v: i32| v.abs() < 1_000_000;
    (is_sane(step) && is_sane(first)).then_some(Condition::Child { step, first })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ids of the elements that a selector is for.
    fn select(selector: &str) -> String {
        let document = Document::parse(
            "<main id=m><p id=a class='x y'>1<b id=b>2</b></p><p id=c>3</p>\
             <div id=d class=x><p id=e lang=vi>4</p></div></main>",
        );
        let Some(selector) = Selector::parse(selector) else {
            return "invalid".into();
        };
        let ids = 0..document.nodes.len();
        let ids = ids.filter(|id| selector.matches(&document, *id));
        let ids = ids.filter_map(|id| document.element(id)?.attribute("id"));
        ids.collect()
    }

    #[test]
    fn selectors_find_their_elements() {
        assert_eq!(select("p"), "ace");
        assert_eq!(select("main > p"), "ac");
        assert_eq!(select("main p"), "ace");
        assert_eq!(select(".x.y"), "a");
        assert_eq!(select("p.x"), "a");
        assert_eq!(select("#d p"), "e");
        assert_eq!(select("body > main .x>*"), "be");
        assert_eq!(select("[lang]"), "e");
        assert_eq!(select("[lang='vi']"), "e");
        assert_eq!(select("p:first-child"), "ae");
        assert_eq!(select("main > :last-child"), "d");
        assert_eq!(select("main > :nth-child(odd)"), "ad");
        assert_eq!(select("main > :nth-child(-n+2)"), "ac");
        assert_eq!(select("main > :nth-child(2)"), "c");
        for bad in ["a:hover", "p::before", "", ">", "p >", ".", "a[", "p + p"] {
            assert_eq!(select(bad), "invalid", "{bad}");
        }
    }

    #[test]
    fn sheets_are_split_into_rules() {
        let rules = parse(
            "@import 'x'; /* p { } */ @media print { p { color: red } }\n\
             h1, h2 { Color: red; background: url('a;b') ; } p:hover { color: red }\n\
             #a .b c { color: blue !important",
        );
        let names: Vec<_> = rules.iter().map(|r| r.selector.specificity()).collect();
        assert_eq!(names, [(0, 0, 1), (0, 0, 1), (1, 1, 1)]);
        let heading = &rules[0].declarations;
        assert_eq!(
            (heading[0].name.as_str(), heading[0].value.as_str()),
            ("color", "red")
        );
        assert_eq!(heading[1].value, "url('a;b')");
        assert!(rules[2].declarations[0].is_important);
        assert_eq!(rules[2].declarations[0].value, "blue");
    }
}
