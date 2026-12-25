//! Which value every property has on every element: all rules in order of priority, what
//! is inherited from the parent, and lengths in pixels.

use std::rc::Rc;

use pwart::{Color, Point};

use crate::{
    css::{self, Declaration, Rule, split_outside},
    html::{Document, NodeContent, NodeId},
    text::{FontFamily, FontStyle},
};

/// Everything that layout and painting have to know about an element.
#[derive(Clone, Debug)]
pub struct Style {
    // Inherited by everything inside.
    pub color: Color,
    pub font: Rc<FontStyle>,
    pub font_size: f32,
    pub line_height: LineHeight,
    pub text_align: TextAlign,
    pub wrap: Wrap,
    pub list_marker: ListMarker,
    /// Not inherited in CSS, but lines go through everything inside. Close enough.
    pub decoration: Decoration,

    // Not inherited.
    pub display: Display,
    pub width: Length,
    pub height: Length,
    pub min_width: Length,
    pub min_height: Length,
    /// `Auto` stands for `none`.
    pub max_width: Length,
    pub max_height: Length,
    /// Whether the size includes padding and border.
    pub is_border_box: bool,
    pub margin: Sides<Length>,
    pub padding: Sides<Length>,
    pub border_width: Sides<f32>,
    /// `None` stands for the color of the text.
    pub border_color: Sides<Option<Color>>,
    /// In the order of [`pwart::RRect`].
    pub radii: [Length; 4],
    pub background: Color,
    pub gradient: Option<Gradient>,
    pub shadows: Vec<Shadow>,
    pub opacity: f32,
    pub clips: bool,

    pub is_column: bool,
    pub wraps_items: bool,
    pub justify: Justify,
    pub align_items: Align,
    pub align_self: Option<Align>,
    /// Between rows, and between columns.
    pub gap: (f32, f32),
    pub grow: f32,
    pub shrink: f32,
    pub basis: Length,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Length {
    #[default]
    Auto,
    Px(f32),
    /// 1 stands for 100%.
    Fraction(f32),
}

impl Length {
    pub const ZERO: Self = Self::Px(0.0);

    /// `whole` is what percentages refer to. Without it, they are like `auto`, for which
    /// the result is `None`.
    pub fn resolve(self, whole: Option<f32>) -> Option<f32> {
        match self {
            Self::Auto => None,
            Self::Px(v) => Some(v),
            Self::Fraction(v) => whole.map(|whole| v * whole),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sides<T> {
    pub top: T,
    pub right: T,
    pub bottom: T,
    pub left: T,
}

impl<T: Copy> Sides<T> {
    pub fn all(v: T) -> Self {
        Self::new([v; 4])
    }

    /// In the order of CSS.
    pub fn new([top, right, bottom, left]: [T; 4]) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
        }
    }

    pub fn map<U>(self, f: impl Fn(T) -> U) -> Sides<U> {
        Sides {
            top: f(self.top),
            right: f(self.right),
            bottom: f(self.bottom),
            left: f(self.left),
        }
    }

    fn side(&mut self, name: &str) -> Option<&mut T> {
        Some(match name {
            "top" => &mut self.top,
            "right" => &mut self.right,
            "bottom" => &mut self.bottom,
            "left" => &mut self.left,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    None,
    Inline,
    InlineBlock,
    Block,
    ListItem,
    Flex,
    InlineFlex,
}

impl Display {
    pub fn is_inline(self) -> bool {
        matches!(self, Self::Inline | Self::InlineBlock | Self::InlineFlex)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeight {
    /// Up to the font.
    Normal,
    /// Of the font size.
    Factor(f32),
    Px(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    Normal,
    /// On one line, however long.
    None,
    /// Spaces and line breaks as they are in the file.
    Preserve,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListMarker {
    None,
    Disc,
    Circle,
    Decimal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decoration {
    None,
    Underline,
    LineThrough,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    Start,
    Center,
    End,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Stretch,
    Start,
    Center,
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    /// In radians. 0 is up, and it goes clockwise.
    pub angle: f32,
    pub stops: Vec<(f32, Color)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub offset: Point,
    pub blur: f32,
    pub spread: f32,
    pub color: Option<Color>,
    pub is_inset: bool,
}

impl Style {
    fn root() -> Self {
        Self {
            color: Color::BLACK,
            font: Rc::new(FontStyle {
                families: vec![FontFamily::Serif],
                ..FontStyle::default()
            }),
            font_size: 16.0,
            line_height: LineHeight::Normal,
            text_align: TextAlign::Left,
            wrap: Wrap::Normal,
            list_marker: ListMarker::Disc,
            decoration: Decoration::None,
            display: Display::Inline,
            width: Length::Auto,
            height: Length::Auto,
            min_width: Length::Auto,
            min_height: Length::Auto,
            max_width: Length::Auto,
            max_height: Length::Auto,
            is_border_box: false,
            margin: Sides::all(Length::ZERO),
            padding: Sides::all(Length::ZERO),
            border_width: Sides::all(0.0),
            border_color: Sides::all(None),
            radii: [Length::ZERO; 4],
            background: Color::TRANSPARENT,
            gradient: None,
            shadows: Vec::new(),
            opacity: 1.0,
            clips: false,
            is_column: false,
            wraps_items: false,
            justify: Justify::Start,
            align_items: Align::Stretch,
            align_self: None,
            gap: (0.0, 0.0),
            grow: 0.0,
            shrink: 1.0,
            basis: Length::Auto,
        }
    }

    /// For something inside without rules of its own.
    pub fn inherited(&self, display: Display) -> Self {
        Self {
            color: self.color,
            font: self.font.clone(),
            font_size: self.font_size,
            line_height: self.line_height,
            text_align: self.text_align,
            wrap: self.wrap,
            list_marker: self.list_marker,
            decoration: self.decoration,
            display,
            ..Self::root()
        }
    }
}

/// The style of every node. Text has that of its parent.
pub fn compute(document: &Document, viewport: (f32, f32)) -> Vec<Rc<Style>> {
    let mut rules = css::parse(include_str!("browser.css"));
    let own_rules = rules.len();
    for sheet in document.texts_in("style") {
        rules.extend(css::parse(sheet));
    }
    let mut styles: Vec<Rc<Style>> = Vec::with_capacity(document.nodes.len());
    // Parents come before their children in the list.
    for (id, node) in document.nodes.iter().enumerate() {
        let parent = node.parent.map(|parent| styles[parent].clone());
        let NodeContent::Element(element) = &node.content else {
            styles.push(parent.unwrap_or_else(|| Rc::new(Style::root())));
            continue;
        };
        let mut inline = Vec::new();
        for name in ["width", "height"] {
            // Weaker than style sheets in CSS, but these rarely disagree.
            if let Some(size) = element.attribute(name).filter(|_| element.tag == "img") {
                inline.extend(css::parse_declarations(&format!("{name}: {size}px")));
            }
        }
        inline.extend(css::parse_declarations(
            element.attribute("style").unwrap_or_default(),
        ));
        let declarations = cascade(document, id, &rules, own_rules, &inline);
        let parent = parent.map_or_else(Style::root, |p| (*p).clone());
        let root_size = styles.first().map(|style| style.font_size);
        styles.push(Rc::new(apply(&declarations, &parent, root_size, viewport)));
    }
    styles
}

/// All declarations for an element, the strongest last.
fn cascade<'d>(
    document: &Document,
    id: NodeId,
    rules: &'d [Rule],
    own_rules: usize,
    inline: &'d [Declaration],
) -> Vec<&'d Declaration> {
    let mut found = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        if rule.selector.matches(document, id) {
            let origin = u8::from(index >= own_rules);
            found.push((origin, rule.selector.specificity(), &rule.declarations[..]));
        }
    }
    found.push((2, (0, 0, 0), inline));
    // Stable, so later rules win among equals.
    found.sort_by_key(|(origin, specificity, _)| (*origin, *specificity));
    let mut all: Vec<_> = found.into_iter().flat_map(|(_, _, d)| d).collect();
    all.sort_by_key(|d| d.is_important);
    all
}

fn apply(
    declarations: &[&Declaration],
    parent: &Style,
    root_size: Option<f32>,
    viewport: (f32, f32),
) -> Style {
    let mut style = parent.inherited(Display::Inline);
    let mut units = Units {
        font_size: parent.font_size,
        root_size: root_size.unwrap_or(16.0),
        viewport,
    };
    // Other lengths can refer to the font size, wherever it is.
    let is_font = |d: &&&Declaration| matches!(d.name.as_str(), "font" | "font-size");
    for d in declarations.iter().filter(is_font) {
        set(&mut style, &d.name, &d.value, parent, &units);
    }
    units.font_size = style.font_size;
    units.root_size = root_size.unwrap_or(style.font_size);
    for d in declarations.iter().filter(|d| d.name != "font-size") {
        if d.name == "font" {
            // The size is known already, and in relation to the parent.
            let size = style.font_size;
            set(&mut style, &d.name, &d.value, parent, &units);
            style.font_size = size;
        } else {
            set(&mut style, &d.name, &d.value, parent, &units);
        }
    }
    style
}

struct Units {
    font_size: f32,
    root_size: f32,
    viewport: (f32, f32),
}

/// Far more than any page needs, and far from where `f32` gets coarse or infinite.
const MAX_NUMBER: f32 = 1e6;

fn number(text: &str) -> Option<f32> {
    let value: f32 = text.parse().ok()?;
    (!value.is_nan()).then(|| value.clamp(-MAX_NUMBER, MAX_NUMBER))
}

impl Units {
    fn length(&self, text: &str) -> Option<Length> {
        if text == "auto" {
            return Some(Length::Auto);
        }
        if let Some(percent) = text.strip_suffix('%') {
            return Some(Length::Fraction(number(percent)? / 100.0));
        }
        self.px(text).map(Length::Px)
    }

    fn px(&self, text: &str) -> Option<f32> {
        let unit = text.trim_start_matches(|c: char| c.is_ascii_digit() || "+-.".contains(c));
        let value = number(&text[..text.len() - unit.len()])?;
        let factor = match unit {
            "px" => 1.0,
            "em" => self.font_size,
            "rem" => self.root_size,
            "vw" => self.viewport.0 / 100.0,
            "vh" => self.viewport.1 / 100.0,
            "pt" => 4.0 / 3.0,
            "" if value == 0.0 => 1.0,
            _ => return None,
        };
        Some((value * factor).clamp(-MAX_NUMBER, MAX_NUMBER))
    }

    /// No negative values, which are invalid for most properties.
    fn size(&self, text: &str) -> Option<Length> {
        let length = self.length(text)?;
        let is_negative = matches!(length, Length::Px(v) | Length::Fraction(v) if v < 0.0);
        (!is_negative).then_some(length)
    }

    fn border_width(&self, text: &str) -> Option<f32> {
        match text {
            "thin" => Some(1.0),
            "medium" => Some(3.0),
            "thick" => Some(5.0),
            // Widths become whole pixels, but never vanish.
            _ => {
                let width = self.px(text).filter(|v| *v >= 0.0)?;
                Some(if width > 0.0 && width < 1.0 {
                    1.0
                } else {
                    width.floor()
                })
            }
        }
    }
}

/// Changes one property. Ignores what it does not know, as CSS demands. `None` only
/// serves to stop early.
fn set(style: &mut Style, name: &str, value: &str, parent: &Style, units: &Units) -> Option<()> {
    if value == "inherit" {
        return inherit(style, name, parent);
    }
    let words = split_outside(value, char::is_whitespace);
    let is_one = words.len() == 1;
    match name {
        "color" => style.color = color(value)?,
        "font-family" => Rc::make_mut(&mut style.font).families = families(value),
        "font-weight" => Rc::make_mut(&mut style.font).weight = weight(value, parent)?,
        "font-style" => Rc::make_mut(&mut style.font).is_italic = is_italic(value)?,
        "font-size" => style.font_size = font_size(value, parent, units)?,
        "font" => font(style, value, parent, units)?,
        "line-height" => style.line_height = line_height(value, units)?,
        "text-align" => {
            style.text_align = match value {
                "left" | "start" | "justify" => TextAlign::Left,
                "center" => TextAlign::Center,
                "right" | "end" => TextAlign::Right,
                _ => return None,
            }
        }
        "white-space" => {
            style.wrap = match value {
                "normal" => Wrap::Normal,
                "nowrap" => Wrap::None,
                "pre" => Wrap::Preserve,
                _ => return None,
            }
        }
        "text-decoration" | "text-decoration-line" => {
            style.decoration = match *words.first()? {
                "none" => Decoration::None,
                "underline" => Decoration::Underline,
                "line-through" => Decoration::LineThrough,
                _ => return None,
            }
        }
        "list-style" | "list-style-type" => {
            style.list_marker = words.iter().find_map(|word| match *word {
                "none" => Some(ListMarker::None),
                "disc" => Some(ListMarker::Disc),
                "circle" => Some(ListMarker::Circle),
                "decimal" => Some(ListMarker::Decimal),
                _ => None,
            })?;
        }
        "display" => {
            style.display = match value {
                "none" => Display::None,
                "inline" => Display::Inline,
                "inline-block" => Display::InlineBlock,
                "block" | "flow-root" => Display::Block,
                "list-item" => Display::ListItem,
                "flex" => Display::Flex,
                "inline-flex" => Display::InlineFlex,
                _ => return None,
            }
        }
        "width" => style.width = units.size(value)?,
        "height" => style.height = units.size(value)?,
        "min-width" => style.min_width = units.size(value)?,
        "min-height" => style.min_height = units.size(value)?,
        "max-width" => style.max_width = max_size(value, units)?,
        "max-height" => style.max_height = max_size(value, units)?,
        "box-sizing" => style.is_border_box = value == "border-box",
        "margin" => style.margin = sides(&words, |w| units.length(w))?,
        "padding" => style.padding = sides(&words, |w| padding(w, units))?,
        "border-radius" => {
            // The second half, after a slash, would make the corners elliptical.
            let words: Vec<_> = words
                .iter()
                .map_while(|w| (*w != "/").then_some(*w))
                .collect();
            let sides = sides(&words, |w| padding(w, units))?;
            // The same shorthand, but it goes around the corners.
            style.radii = [sides.top, sides.right, sides.bottom, sides.left];
        }
        "border-width" => style.border_width = sides(&words, |w| units.border_width(w))?,
        "border-color" => style.border_color = sides(&words, |w| color(w).map(Some))?,
        "border" => {
            let (width, color) = border(&words, units)?;
            style.border_width = Sides::all(width);
            style.border_color = Sides::all(color);
        }
        "background" | "background-color" | "background-image" => {
            background(style, name, value)?;
        }
        "box-shadow" => {
            let list = split_outside(value, |c| c == ',');
            let shadows: Option<Vec<_>> = list.iter().map(|s| shadow(s, units)).collect();
            style.shadows = if value == "none" {
                Vec::new()
            } else {
                shadows?
            };
        }
        "opacity" => style.opacity = number(value)?.clamp(0.0, 1.0),
        "overflow" => style.clips = value != "visible",
        "flex-direction" => {
            style.is_column = match value {
                "row" => false,
                "column" => true,
                _ => return None,
            }
        }
        "flex-wrap" => style.wraps_items = value == "wrap",
        "justify-content" => {
            style.justify = match value {
                "flex-start" | "start" | "normal" => Justify::Start,
                "center" => Justify::Center,
                "flex-end" | "end" => Justify::End,
                "space-between" => Justify::SpaceBetween,
                "space-around" => Justify::SpaceAround,
                "space-evenly" => Justify::SpaceEvenly,
                _ => return None,
            }
        }
        "align-items" => style.align_items = align(value)?,
        "align-self" if value == "auto" => style.align_self = None,
        "align-self" => style.align_self = Some(align(value)?),
        "gap" => {
            let row = units.px(words.first()?).filter(|v| *v >= 0.0)?;
            let column = if is_one {
                row
            } else {
                units.px(words[1])?.max(0.0)
            };
            style.gap = (row, column);
        }
        "row-gap" => style.gap.0 = units.px(value)?.max(0.0),
        "column-gap" => style.gap.1 = units.px(value)?.max(0.0),
        "flex-grow" => style.grow = number(value)?.max(0.0),
        "flex-shrink" => style.shrink = number(value)?.max(0.0),
        "flex-basis" => style.basis = units.size(value)?,
        "flex" => flex(style, &words, units)?,
        _ => return set_side(style, name, value, units),
    }
    Some(())
}

/// `margin-left`, `border-top`, `border-left-color` and so on.
fn set_side(style: &mut Style, name: &str, value: &str, units: &Units) -> Option<()> {
    let (property, rest) = name.split_once('-')?;
    let (side, detail) = rest.split_once('-').unwrap_or((rest, ""));
    match (property, detail) {
        ("margin", "") => *style.margin.side(side)? = units.length(value)?,
        ("padding", "") => *style.padding.side(side)? = padding(value, units)?,
        ("border", "") => {
            let (width, color) = border(&split_outside(value, char::is_whitespace), units)?;
            *style.border_width.side(side)? = width;
            *style.border_color.side(side)? = color;
        }
        ("border", "width") => *style.border_width.side(side)? = units.border_width(value)?,
        ("border", "color") => *style.border_color.side(side)? = Some(color(value)?),
        _ => return None,
    }
    Some(())
}

/// Only for properties that pages commonly do this with.
fn inherit(style: &mut Style, name: &str, parent: &Style) -> Option<()> {
    match name {
        "color" => style.color = parent.color,
        "font" => {
            style.font = parent.font.clone();
            style.font_size = parent.font_size;
            style.line_height = parent.line_height;
        }
        "font-family" => {
            let families = parent.font.families.clone();
            Rc::make_mut(&mut style.font).families = families;
        }
        "font-size" => style.font_size = parent.font_size,
        "font-weight" => Rc::make_mut(&mut style.font).weight = parent.font.weight,
        "line-height" => style.line_height = parent.line_height,
        "text-align" => style.text_align = parent.text_align,
        "text-decoration" => style.decoration = parent.decoration,
        "background" | "background-color" => style.background = parent.background,
        _ => return None,
    }
    Some(())
}

/// One to four values, as for `margin`.
fn sides<T: Copy>(words: &[&str], parse: impl Fn(&str) -> Option<T>) -> Option<Sides<T>> {
    let values: Option<Vec<T>> = words.iter().map(|word| parse(word)).collect();
    Some(Sides::new(match values?[..] {
        [a] => [a; 4],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => return None,
    }))
}

fn padding(text: &str, units: &Units) -> Option<Length> {
    units.size(text).filter(|l| *l != Length::Auto)
}

fn max_size(text: &str, units: &Units) -> Option<Length> {
    match text {
        "none" => Some(Length::Auto),
        _ => padding(text, units),
    }
}

/// Every style except for `none` is drawn as a solid line.
fn border(words: &[&str], units: &Units) -> Option<(f32, Option<Color>)> {
    let (mut width, mut found, mut has_style) = (3.0, None, false);
    for word in words {
        match *word {
            "none" | "hidden" => return Some((0.0, None)),
            "solid" | "dashed" | "dotted" | "double" | "inset" | "outset" => has_style = true,
            "0" => width = 0.0,
            _ => match units.border_width(word) {
                Some(w) => width = w,
                None => found = Some(color(word)?),
            },
        }
    }
    Some((if has_style { width } else { 0.0 }, found))
}

fn background(style: &mut Style, name: &str, value: &str) -> Option<()> {
    let gradient = value
        .strip_prefix("linear-gradient(")
        .and_then(|v| v.strip_suffix(')'));
    if let Some(gradient) = gradient {
        style.gradient = Some(linear_gradient(gradient)?);
    } else if value == "none" {
        style.gradient = None;
    } else {
        style.background = color(value)?;
        if name == "background" {
            style.gradient = None;
        }
    }
    Some(())
}

/// `to right, red, blue 80%`
fn linear_gradient(text: &str) -> Option<Gradient> {
    let mut parts = split_outside(text, |c| c == ',');
    let angle = match *parts.first()? {
        "to top" => Some(0.0),
        "to right" => Some(90.0),
        "to bottom" => Some(180.0),
        "to left" => Some(270.0),
        first => first.strip_suffix("deg").and_then(number),
    };
    if angle.is_some() {
        parts.remove(0);
    }
    let mut stops: Vec<(Option<f32>, Color)> = Vec::new();
    for part in &parts {
        let words = split_outside(part, char::is_whitespace);
        let position = match words.get(1) {
            Some(word) => Some(number(word.strip_suffix('%')?)? / 100.0),
            None => None,
        };
        stops.push((position, color(words.first()?)?));
    }
    let last = stops.len().checked_sub(1).filter(|last| *last > 0)?;
    stops[0].0.get_or_insert(0.0);
    stops[last].0.get_or_insert(1.0);
    // Those without a position are spread evenly between their neighbors.
    let mut result: Vec<(f32, Color)> = Vec::new();
    for (index, (position, color)) in stops.iter().enumerate() {
        let position = position.unwrap_or_else(|| {
            let before = result[index - 1].0;
            let mut after = stops[index..].iter().enumerate();
            let next = after.find_map(|(i, s)| Some((i, s.0?)));
            let (distance, next) = next.unwrap_or((1, 1.0));
            before + (next - before) / (distance + 1) as f32
        });
        result.push((position, *color));
    }
    Some(Gradient {
        angle: angle.unwrap_or(180.0_f32).to_radians(),
        stops: result,
    })
}

/// `0 2px 8px rgba(0, 0, 0, 0.2)`
fn shadow(text: &str, units: &Units) -> Option<Shadow> {
    let (mut lengths, mut found, mut is_inset) = (Vec::new(), None, false);
    for word in split_outside(text, char::is_whitespace) {
        if word == "inset" {
            is_inset = true;
        } else if let Some(length) = units.px(word) {
            lengths.push(length);
        } else {
            found = Some(color(word)?);
        }
    }
    let at = |i: usize| lengths.get(i).copied().unwrap_or(0.0);
    (2..=4).contains(&lengths.len()).then(|| Shadow {
        offset: Point::new(at(0), at(1)),
        blur: at(2).max(0.0),
        spread: at(3),
        color: found,
        is_inset,
    })
}

fn flex(style: &mut Style, words: &[&str], units: &Units) -> Option<()> {
    (style.grow, style.shrink, style.basis) = match words {
        ["none"] => (0.0, 0.0, Length::Auto),
        ["auto"] => (1.0, 1.0, Length::Auto),
        _ => {
            let (mut factors, mut basis) = (Vec::new(), Length::ZERO);
            for word in words {
                match number(word).filter(|_| factors.len() < 2) {
                    Some(factor) => factors.push(factor.max(0.0)),
                    None => basis = units.size(word)?,
                }
            }
            let at = |i: usize| factors.get(i).copied().unwrap_or(1.0);
            (at(0), at(1), basis)
        }
    };
    Some(())
}

fn align(value: &str) -> Option<Align> {
    Some(match value {
        "stretch" | "normal" => Align::Stretch,
        "flex-start" | "start" => Align::Start,
        "center" => Align::Center,
        "flex-end" | "end" => Align::End,
        _ => return None,
    })
}

/// `italic bold 14px/1.5 Georgia, serif`
fn font(style: &mut Style, value: &str, parent: &Style, units: &Units) -> Option<()> {
    let words = split_outside(value, |c| c.is_whitespace() || c == ',');
    let mut font = FontStyle::default();
    for word in &words {
        if *word == "normal" {
            continue;
        }
        if let Some(italic) = is_italic(word) {
            font.is_italic = italic;
        } else if let Some(weight) = weight(word, parent) {
            font.weight = weight;
        } else {
            let (size, height) = match word.split_once('/') {
                Some((size, height)) => (size, line_height(height, units)?),
                None => (*word, LineHeight::Normal),
            };
            style.font_size = font_size(size, parent, units)?;
            style.line_height = height;
            let after = value.find(word)? + word.len();
            font.families = families(&value[after..]);
            style.font = Rc::new(font);
            return Some(());
        }
    }
    None
}

fn font_size(value: &str, parent: &Style, units: &Units) -> Option<f32> {
    Some(match value {
        "small" => 13.0,
        "medium" => 16.0,
        "large" => 18.0,
        "smaller" => parent.font_size / 1.2,
        "larger" => parent.font_size * 1.2,
        _ => units.size(value)?.resolve(Some(parent.font_size))?,
    })
}

fn line_height(value: &str, units: &Units) -> Option<LineHeight> {
    if value == "normal" {
        return Some(LineHeight::Normal);
    }
    if let Some(factor) = number(value) {
        return (factor >= 0.0).then_some(LineHeight::Factor(factor));
    }
    let height = units.size(value)?.resolve(Some(units.font_size))?;
    Some(LineHeight::Px(height))
}

fn families(value: &str) -> Vec<FontFamily> {
    let parse = |name: &str| match name {
        "serif" => FontFamily::Serif,
        "sans-serif" => FontFamily::SansSerif,
        "monospace" => FontFamily::Monospace,
        "system-ui" | "-apple-system" => FontFamily::System,
        _ => FontFamily::Named(name.trim_matches(['"', '\'']).to_string()),
    };
    let names = split_outside(value, |c| c == ',');
    names.into_iter().map(parse).collect()
}

fn weight(value: &str, parent: &Style) -> Option<u16> {
    Some(match value {
        "normal" => 400,
        "bold" => 700,
        "bolder" if parent.font.weight < 600 => 700,
        "bolder" => 900,
        "lighter" => 400,
        _ => value.parse().ok().filter(|w| (1..=1000).contains(w))?,
    })
}

fn is_italic(value: &str) -> Option<bool> {
    match value {
        "normal" => Some(false),
        "italic" | "oblique" => Some(true),
        _ => None,
    }
}

pub fn color(text: &str) -> Option<Color> {
    if let Some(hex) = text.strip_prefix('#') {
        return hex_color(hex);
    }
    let (name, inside) = match text.split_once('(') {
        Some((name, inside)) => (name, inside.strip_suffix(')')?),
        None => return named_color(&text.to_ascii_lowercase()),
    };
    if name != "rgb" && name != "rgba" {
        return None;
    }
    let is_separator = |c: char| c == ',' || c == '/' || c.is_whitespace();
    let parts: Vec<_> = split_outside(inside, is_separator);
    let channel = |text: &str, max: f32| {
        let value = match text.strip_suffix('%') {
            Some(percent) => number(percent)? / 100.0,
            None => number(text)? / max,
        };
        Some(value.clamp(0.0, 1.0))
    };
    let [r, g, b, ref alpha @ ..] = parts[..] else {
        return None;
    };
    let alpha = match alpha {
        [] => 1.0,
        [a] => channel(a, 1.0)?,
        _ => return None,
    };
    Some(Color::new(
        channel(r, 255.0)?,
        channel(g, 255.0)?,
        channel(b, 255.0)?,
        alpha,
    ))
}

fn hex_color(hex: &str) -> Option<Color> {
    let digits: Option<Vec<u8>> = hex.chars().map(|c| Some(c.to_digit(16)? as u8)).collect();
    let digits = digits?;
    let channels: Vec<u8> = match digits.len() {
        3 | 4 => digits.iter().map(|d| d * 17).collect(),
        6 | 8 => digits.chunks(2).map(|d| d[0] * 16 + d[1]).collect(),
        _ => return None,
    };
    let alpha = channels.get(3).copied().unwrap_or(255);
    Some(Color::from_rgba8(
        channels[0],
        channels[1],
        channels[2],
        alpha,
    ))
}

/// The most common ones.
fn named_color(name: &str) -> Option<Color> {
    let rgb = match name {
        "transparent" => return Some(Color::TRANSPARENT),
        "black" => 0x000000,
        "white" => 0xffffff,
        "gray" | "grey" => 0x808080,
        "silver" => 0xc0c0c0,
        "lightgray" | "lightgrey" => 0xd3d3d3,
        "darkgray" | "darkgrey" => 0xa9a9a9,
        "whitesmoke" => 0xf5f5f5,
        "red" => 0xff0000,
        "crimson" => 0xdc143c,
        "tomato" => 0xff6347,
        "orange" => 0xffa500,
        "gold" => 0xffd700,
        "yellow" => 0xffff00,
        "green" => 0x008000,
        "lime" => 0x00ff00,
        "teal" => 0x008080,
        "cyan" | "aqua" => 0x00ffff,
        "blue" => 0x0000ff,
        "navy" => 0x000080,
        "steelblue" => 0x4682b4,
        "purple" => 0x800080,
        "indigo" => 0x4b0082,
        "magenta" | "fuchsia" => 0xff00ff,
        "pink" => 0xffc0cb,
        "brown" => 0xa52a2a,
        "maroon" => 0x800000,
        "olive" => 0x808000,
        _ => return None,
    };
    let [_, r, g, b] = u32::to_be_bytes(rgb);
    Some(Color::from_rgba8(r, g, b, 255))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The style of the element with id `x`.
    fn style(source: &str) -> Style {
        let document = Document::parse(source);
        let styles = compute(&document, (1000.0, 500.0));
        let is_x = |id: &NodeId| document.element(*id).and_then(|e| e.attribute("id")) == Some("x");
        let id = (0..document.nodes.len()).find(is_x).unwrap();
        (*styles[id]).clone()
    }

    #[test]
    fn the_strongest_rule_wins() {
        let red = Color::new(1.0, 0.0, 0.0, 1.0);
        for sheet in [
            "p { color: red }",
            "p { color: blue } p { color: red }",
            ".c { color: red } p { color: blue }",
            "p { color: red !important } #x { color: blue }",
            "body { color: red }",
            "p { color: red; color: nonsense }",
        ] {
            let source = format!("<style>{sheet}</style><p id=x class=c>");
            assert_eq!(style(&source).color, red, "{sheet}");
        }
        assert_eq!(
            style("<style>p{color:blue}</style><p id=x style='color:red'>").color,
            red
        );
    }

    #[test]
    fn lengths_are_relative_to_the_right_font_size() {
        let source = "<style>html { font-size: 10px } div { font-size: 2em }
            #x { padding: 1em 2rem; font-size: 1.5em; width: 50%; height: 10vh }</style>
            <div><p id=x>";
        let style = style(source);
        assert_eq!(style.font_size, 30.0);
        assert_eq!(style.padding.top, Length::Px(30.0));
        assert_eq!(style.padding.left, Length::Px(20.0));
        assert_eq!(style.width, Length::Fraction(0.5));
        assert_eq!(style.height, Length::Px(50.0));
    }

    #[test]
    fn shorthands_are_taken_apart() {
        let style = style(
            "<p id=x style='margin: 1px 2px 3px; border: 2px solid red; border-left: none; \
             flex: 1; font: italic bold 20px/1.5 \"My Font\", serif; border-radius: 4px 8px; \
             box-shadow: 0 1px 2px rgba(0, 0, 0, .5), inset 0 0 0 1px blue; \
             background: linear-gradient(to right, red, white, blue 50%)'>",
        );
        let margin = style.margin;
        assert_eq!(
            (margin.left, margin.bottom),
            (Length::Px(2.0), Length::Px(3.0))
        );
        assert_eq!(
            (style.border_width.top, style.border_width.left),
            (2.0, 0.0)
        );
        assert_eq!(
            (style.grow, style.shrink, style.basis),
            (1.0, 1.0, Length::ZERO)
        );
        assert_eq!((style.font.weight, style.font.is_italic), (700, true));
        let families = [FontFamily::Named("My Font".into()), FontFamily::Serif];
        assert_eq!(style.font.families, families);
        assert_eq!(
            (style.font_size, style.line_height),
            (20.0, LineHeight::Factor(1.5))
        );
        assert_eq!(style.radii[3], Length::Px(8.0));
        assert_eq!(style.shadows.len(), 2);
        assert!(style.shadows[1].is_inset);
        let positions: Vec<_> = style.gradient.unwrap().stops.iter().map(|s| s.0).collect();
        assert_eq!(positions, [0.0, 0.25, 0.5]);
    }

    #[test]
    fn colors_are_read() {
        let gray = Color::from_rgba8(0x11, 0x22, 0x33, 0xff);
        assert_eq!(color("#123"), Some(gray));
        assert_eq!(color("#112233"), Some(gray));
        assert_eq!(color("rgb(17, 34, 51)"), Some(gray));
        assert_eq!(color("rgb(17 34 51 / 50%)"), Some(gray.with_alpha(0.5)));
        for bad in [
            "#12",
            "#ggg",
            "rgb(1,2)",
            "rgb(1,2,3",
            "",
            "#đđđ",
            "hsl(1,2,3)",
        ] {
            assert_eq!(color(bad), None, "{bad}");
        }
    }
}
