//! What the program does, without a window: it takes input and makes pictures.

use std::{cell::OnceCell, ops::Range};

use pwart::{
    Affine, BoxShadow, Canvas, Cap, Color, FillRule, Filter, Join, Paint, Path, PathBuilder,
    Picture, Point, RRect, Rect, Stroke,
    gpu::{Error, Renderer, TileCache, TiledPicture, hal::Backend},
};

use crate::layout::{TextLayout, Typesetter, next, previous};

const SIDEBAR: f32 = 280.0;
const HEADER: f32 = 116.0;
const ROW: f32 = 68.0;
const FOOTER: f32 = 44.0;
const MARGIN: f32 = 48.0;
const TITLE_SIZE: f32 = 28.0;
const TEXT_SIZE: f32 = 16.0;

pub struct Note {
    pub title: String,
    pub body: String,
}

/// Everything in layout pixels. Device pixels only appear in `draw`.
pub struct App {
    notes: Vec<Note>,
    selected: usize,
    /// Cursor and the other end of the selection, as byte indices of the body.
    cursor: usize,
    anchor: usize,
    /// Text of the input method that is not final yet.
    preedit: String,
    is_dark: bool,
    is_cursor_visible: bool,
    /// What is under the pointer.
    hovered: Option<Target>,
    is_selecting: bool,
    list_scroll: f32,
    text_scroll: f32,
    size: (f32, f32),
    pointer: Point,
    typesetter: Typesetter,
    /// Thrown away whenever the text or its width changes.
    body: OnceCell<TextLayout>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Note(usize),
    NewNote,
    Theme,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Backspace,
    Delete,
}

struct Theme {
    window: Color,
    sidebar: Color,
    ink: Color,
    faint: Color,
    accent: Color,
    selection: Color,
    line: Color,
    glass: Color,
}

impl Theme {
    const LIGHT: Self = Self {
        window: Color::new(1.0, 1.0, 1.0, 1.0),
        sidebar: Color::new(0.96, 0.96, 0.97, 1.0),
        ink: Color::new(0.11, 0.11, 0.13, 1.0),
        faint: Color::new(0.45, 0.45, 0.5, 1.0),
        accent: Color::new(0.36, 0.36, 0.9, 1.0),
        selection: Color::new(0.36, 0.36, 0.9, 0.22),
        line: Color::new(0.0, 0.0, 0.0, 0.08),
        glass: Color::new(1.0, 1.0, 1.0, 0.7),
    };
    const DARK: Self = Self {
        window: Color::new(0.12, 0.12, 0.14, 1.0),
        sidebar: Color::new(0.16, 0.16, 0.18, 1.0),
        ink: Color::new(0.93, 0.93, 0.95, 1.0),
        faint: Color::new(0.6, 0.6, 0.66, 1.0),
        accent: Color::new(0.5, 0.5, 1.0, 1.0),
        selection: Color::new(0.5, 0.5, 1.0, 0.35),
        line: Color::new(1.0, 1.0, 1.0, 0.1),
        glass: Color::new(0.14, 0.14, 0.17, 0.7),
    };
}

/// Finished parts of the two areas that scroll.
pub struct Caches<B: Backend> {
    list: TileCache<B>,
    text: TileCache<B>,
}

impl<B: Backend> Default for Caches<B> {
    fn default() -> Self {
        Self {
            list: TileCache::new(),
            text: TileCache::new(),
        }
    }
}

impl App {
    pub fn new(notes: Vec<Note>) -> Self {
        Self {
            notes,
            selected: 0,
            cursor: 0,
            anchor: 0,
            preedit: String::new(),
            is_dark: false,
            is_cursor_visible: true,
            hovered: None,
            is_selecting: false,
            list_scroll: 0.0,
            text_scroll: 0.0,
            size: (1000.0, 680.0),
            pointer: Point::default(),
            typesetter: Typesetter::default(),
            body: OnceCell::new(),
        }
    }

    // ---- Where things are

    fn list_area(&self) -> Rect {
        Rect::from_ltrb(0.0, HEADER, SIDEBAR, self.size.1)
    }

    fn text_area(&self) -> Rect {
        Rect::from_ltrb(SIDEBAR, 0.0, self.size.0, self.size.1)
    }

    fn footer(&self) -> Rect {
        let area = self.text_area();
        Rect::from_ltrb(area.left, area.bottom - FOOTER, area.right, area.bottom)
    }

    fn theme_button(&self) -> Rect {
        Rect::from_xywh(SIDEBAR - 44.0, 18.0, 28.0, 28.0)
    }

    fn new_button(&self) -> Rect {
        Rect::from_xywh(16.0, 62.0, SIDEBAR - 32.0, 36.0)
    }

    /// Of the title, relative to the text area without scrolling.
    fn title_top(&self) -> f32 {
        40.0
    }

    fn body_origin(&self) -> Point {
        Point::new(MARGIN, self.title_top() + 60.0)
    }

    fn body_width(&self) -> f32 {
        (self.text_area().width() - 2.0 * MARGIN).max(80.0)
    }

    fn target_at(&self, p: Point) -> Option<Target> {
        let contains = |r: Rect| r.left <= p.x && p.x < r.right && r.top <= p.y && p.y < r.bottom;
        if contains(self.theme_button()) {
            Some(Target::Theme)
        } else if contains(self.new_button()) {
            Some(Target::NewNote)
        } else if contains(self.list_area()) {
            let row = (p.y - HEADER + self.list_scroll) / ROW;
            let row = row as usize;
            (row < self.notes.len()).then_some(Target::Note(row))
        } else if contains(self.text_area()) {
            Some(Target::Text)
        } else {
            None
        }
    }

    // ---- Text

    /// The body with the unfinished input at the cursor.
    fn shown_body(&self) -> String {
        let body = &self.notes[self.selected].body;
        format!(
            "{}{}{}",
            &body[..self.cursor],
            self.preedit,
            &body[self.cursor..]
        )
    }

    fn body_layout(&mut self) -> &TextLayout {
        if self.body.get().is_none() {
            let (text, width) = (self.shown_body(), self.body_width());
            let layout = self.typesetter.layout(&text, TEXT_SIZE, width);
            let _ = self.body.set(layout);
        }
        self.body.get_or_init(|| unreachable!("was just set"))
    }

    fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    fn move_to(&mut self, index: usize, keeps_anchor: bool) {
        self.cursor = index;
        if !keeps_anchor {
            self.anchor = index;
        }
        self.is_cursor_visible = true;
        self.scroll_to_cursor();
    }

    fn replace_selection(&mut self, with: &str) {
        let range = self.selection();
        let body = &mut self.notes[self.selected].body;
        body.replace_range(range.clone(), with);
        self.body.take();
        self.move_to(range.start + with.len(), false);
    }

    fn scroll_to_cursor(&mut self) {
        let cursor = self.cursor;
        let top = self.body_origin().y + self.body_layout().cursor(cursor).top;
        let view = self.size.1 - FOOTER;
        let line = self.body_layout().line_height;
        self.text_scroll = self
            .text_scroll
            .clamp((top + 2.0 * line - view).max(0.0), (top - line).max(0.0));
    }

    fn select_note(&mut self, index: usize) {
        self.selected = index;
        (self.cursor, self.anchor) = (0, 0);
        self.preedit.clear();
        self.text_scroll = 0.0;
        self.body.take();
    }

    // ---- Input. Each function returns whether something has to be drawn.

    pub fn resize(&mut self, width: f32, height: f32) {
        self.size = (width, height);
        self.body.take();
        self.scroll(0.0);
    }

    pub fn blink(&mut self) {
        self.is_cursor_visible = !self.is_cursor_visible;
    }

    pub fn pointer_moved(&mut self, p: Point) -> bool {
        self.pointer = p;
        if self.is_selecting {
            let index = self.index_at_pointer();
            self.move_to(index, true);
            return true;
        }
        let hovered = self.target_at(p);
        std::mem::replace(&mut self.hovered, hovered) != hovered
    }

    pub fn is_over_text(&self) -> bool {
        self.hovered == Some(Target::Text)
    }

    fn index_at_pointer(&mut self) -> usize {
        let area = self.text_area();
        let origin = self.body_origin();
        let p = Point::new(
            self.pointer.x - area.left - origin.x,
            self.pointer.y - area.top - origin.y + self.text_scroll,
        );
        self.body_layout().index_at(p)
    }

    pub fn pressed(&mut self, extends_selection: bool) -> bool {
        match self.target_at(self.pointer) {
            Some(Target::Theme) => self.is_dark = !self.is_dark,
            Some(Target::Note(index)) => self.select_note(index),
            Some(Target::NewNote) => {
                let title = format!("Ghi chú {}", self.notes.len() + 1);
                let body = String::new();
                self.notes.insert(0, Note { title, body });
                self.list_scroll = 0.0;
                self.select_note(0);
            }
            Some(Target::Text) => {
                let index = self.index_at_pointer();
                self.move_to(index, extends_selection);
                self.is_selecting = true;
            }
            None => return false,
        }
        true
    }

    pub fn released(&mut self) {
        self.is_selecting = false;
    }

    /// Moves what is under the pointer. Positive numbers go down.
    pub fn scroll(&mut self, by: f32) -> bool {
        let list = self.list_area();
        if self.pointer.x < SIDEBAR {
            self.list_scroll += by;
        } else {
            self.text_scroll += by;
        }
        let list_end = (self.notes.len() as f32 * ROW - list.height()).max(0.0);
        self.list_scroll = self.list_scroll.clamp(0.0, list_end);
        let height = self.body_origin().y + self.body_layout().height() + 40.0;
        let text_end = (height - (self.size.1 - FOOTER)).max(0.0);
        self.text_scroll = self.text_scroll.clamp(0.0, text_end);
        true
    }

    pub fn typed(&mut self, text: &str) {
        self.preedit.clear();
        self.replace_selection(text);
    }

    /// Unfinished text of an input method, such as `vie` on the way to `viê`.
    pub fn composing(&mut self, text: &str) {
        if !self.selection().is_empty() && !text.is_empty() {
            self.replace_selection("");
        }
        self.preedit = text.to_string();
        self.body.take();
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.notes[self.selected].body.len();
    }

    pub fn selected_text(&self) -> &str {
        &self.notes[self.selected].body[self.selection()]
    }

    pub fn key(&mut self, key: Key, extends_selection: bool) {
        // Belongs to the input method.
        if !self.preedit.is_empty() {
            return;
        }
        let body = self.notes[self.selected].body.clone();
        let (cursor, selection) = (self.cursor, self.selection());
        let has_selection = !selection.is_empty();
        let rect = self.body_layout().cursor(cursor);
        let middle = rect.top + rect.height() / 2.0;
        let index = match key {
            Key::Backspace | Key::Delete => {
                if !has_selection {
                    self.anchor = match key {
                        Key::Backspace => previous(&body, cursor),
                        _ => next(&body, cursor),
                    };
                }
                return self.replace_selection("");
            }
            Key::Left if has_selection && !extends_selection => selection.start,
            Key::Right if has_selection && !extends_selection => selection.end,
            Key::Left => previous(&body, cursor),
            Key::Right => next(&body, cursor),
            Key::Up if rect.top == 0.0 => 0,
            Key::Up => {
                let above = Point::new(rect.left, middle - rect.height());
                self.body_layout().index_at(above)
            }
            Key::Down if rect.bottom >= self.body_layout().height() => body.len(),
            Key::Down => {
                let below = Point::new(rect.left, middle + rect.height());
                self.body_layout().index_at(below)
            }
            Key::Home => self.body_layout().index_at(Point::new(0.0, middle)),
            Key::End => self.body_layout().index_at(Point::new(f32::MAX, middle)),
        };
        self.move_to(index, extends_selection);
    }

    /// For the window of an input method, in layout pixels.
    pub fn cursor_rect(&mut self) -> Rect {
        let index = self.cursor + self.preedit.len();
        let cursor = self.body_layout().cursor(index);
        let (area, origin) = (self.text_area(), self.body_origin());
        let (x, y) = (area.left + origin.x, origin.y - self.text_scroll);
        Affine::translate(x, y).map_rect_bounds(cursor)
    }

    // ---- Output

    /// Draws everything. `scale` is the number of device pixels per layout pixel.
    pub fn draw<B: Backend>(
        &mut self,
        renderer: &mut Renderer<B>,
        caches: &mut Caches<B>,
        target: &B::Texture,
        scale: f32,
    ) -> Result<(), Error> {
        let theme = if self.is_dark {
            &Theme::DARK
        } else {
            &Theme::LIGHT
        };
        let to_device = Affine::scale(scale, scale);
        let (list, text) = (self.list(theme, to_device), self.text(theme, to_device));
        let (below, above) = (self.below(theme, to_device), self.above(theme, to_device));

        renderer.render(&below, target, Some(theme.window))?;
        let areas = [
            (
                &mut caches.list,
                &list,
                self.list_area(),
                self.list_scroll,
                theme.sidebar,
            ),
            (
                &mut caches.text,
                &text,
                self.text_area(),
                self.text_scroll,
                theme.window,
            ),
        ];
        for (cache, picture, area, scroll, background) in areas {
            let content = TiledPicture {
                picture,
                area: to_device.map_rect_bounds(area),
                origin: to_device.map_point(Point::new(area.left, area.top - scroll)),
                background,
            };
            renderer.render_tiled(cache, &content, target, None)?;
        }
        renderer.render(&above, target, None)
    }

    fn record(&self, to_device: Affine, draw: impl FnOnce(&mut Canvas)) -> Picture {
        let window = Rect::from_ltrb(0.0, 0.0, self.size.0, self.size.1);
        let mut canvas = Canvas::new(to_device.map_rect_bounds(window));
        canvas.concat(to_device);
        draw(&mut canvas);
        canvas.finish()
    }

    /// The header of the sidebar.
    fn below(&mut self, theme: &Theme, to_device: Affine) -> Picture {
        let name = self.typesetter.layout("Ghi chú", 20.0, SIDEBAR);
        let new = self.typesetter.layout("Ghi chú mới", 14.0, SIDEBAR);
        let (button, toggle) = (self.new_button(), self.theme_button());
        let is_hovered = |target| self.hovered == Some(target);
        self.record(to_device, |c| {
            let sidebar = Rect::from_ltrb(0.0, 0.0, SIDEBAR, self.size.1);
            c.draw_rect(sidebar, &Paint::fill(theme.sidebar));
            name.draw(c, Point::new(16.0, 17.0), &Paint::fill(theme.ink));

            let shape = RRect::uniform(button, 9.0);
            let depth = if is_hovered(Target::NewNote) {
                7.0
            } else {
                3.0
            };
            let shadow = BoxShadow {
                offset: Point::new(0.0, depth / 3.0),
                blur_sigma: depth,
                spread: 0.0,
                color: Color::new(0.2, 0.2, 0.7, 0.35),
                inset: false,
            };
            c.draw_box_shadow(&shape, &shadow);
            c.draw_rrect(&shape, &Paint::fill(theme.accent));
            let x = button.left + (button.width() - new.width() - 22.0) / 2.0;
            let white = Paint::fill(Color::WHITE);
            c.with_save(|c| {
                c.concat(Affine::translate(x, button.top + 11.0));
                let pen = Stroke::new(1.8).with_cap(Cap::Round);
                c.draw_path(&plus(), &white.clone().with_stroke(pen));
            });
            new.draw(c, Point::new(x + 22.0, button.top + 7.0), &white);

            if is_hovered(Target::Theme) {
                c.draw_rrect(&RRect::uniform(toggle, 7.0), &Paint::fill(theme.line));
            }
            c.concat(Affine::translate(toggle.left + 5.0, toggle.top + 5.0));
            let icon = if self.is_dark { sun() } else { moon() };
            let pen = Stroke::new(1.6).with_cap(Cap::Round).with_join(Join::Round);
            c.draw_path(&icon, &Paint::fill(theme.faint).with_stroke(pen));
        })
    }

    /// All notes, from the top of the first one.
    fn list(&mut self, theme: &Theme, to_device: Affine) -> Picture {
        let width = SIDEBAR - 44.0;
        let mut rows = Vec::new();
        for note in &self.notes {
            let first_line = note.body.lines().find(|l| !l.is_empty());
            let first_line = first_line.unwrap_or("Chưa có nội dung");
            rows.push((
                self.typesetter.label(&note.title, 15.0, width),
                self.typesetter.label(first_line, 13.0, width),
            ));
        }
        self.record(to_device, |c| {
            for (index, (title, preview)) in rows.iter().enumerate() {
                let top = index as f32 * ROW;
                let shape = Rect::from_ltrb(8.0, top + 2.0, SIDEBAR - 8.0, top + ROW - 2.0);
                let shape = RRect::uniform(shape, 9.0);
                let is_selected = index == self.selected;
                let (mut ink, mut faint) = (theme.ink, theme.faint);
                if is_selected {
                    c.draw_rrect(&shape, &Paint::fill(theme.accent));
                    (ink, faint) = (Color::WHITE, Color::new(1.0, 1.0, 1.0, 0.75));
                } else if self.hovered == Some(Target::Note(index)) {
                    c.draw_rrect(&shape, &Paint::fill(theme.line));
                }
                title.draw(c, Point::new(22.0, top + 11.0), &Paint::fill(ink));
                preview.draw(c, Point::new(22.0, top + 35.0), &Paint::fill(faint));
            }
        })
    }

    /// Title and body of the selected note.
    fn text(&mut self, theme: &Theme, to_device: Affine) -> Picture {
        let title = self.notes[self.selected].title.clone();
        let title = self.typesetter.label(&title, TITLE_SIZE, self.body_width());
        let origin = self.body_origin();
        let (selection, cursor) = (self.selection(), self.cursor);
        let composing = cursor..cursor + self.preedit.len();
        let is_cursor_visible = self.is_cursor_visible && selection.is_empty();
        self.body_layout();
        let Some(body) = self.body.get() else {
            return self.record(to_device, |_| {});
        };
        self.record(to_device, |c| {
            let ink = Paint::fill(theme.ink);
            title.draw(c, Point::new(MARGIN, self.title_top()), &ink);
            c.concat(Affine::translate(origin.x, origin.y));
            for rect in body.rects_of(selection) {
                c.draw_rect(rect, &Paint::fill(theme.selection));
            }
            body.draw(c, Point::default(), &ink);
            // The usual sign that this text is not final.
            for rect in body.rects_of(composing.clone()) {
                let line =
                    Rect::from_ltrb(rect.left, rect.bottom - 4.0, rect.right, rect.bottom - 3.0);
                c.draw_rect(line, &ink);
            }
            if is_cursor_visible {
                let cursor = body.cursor(composing.end).outset(0.0, -2.0);
                c.draw_rect(cursor, &Paint::fill(theme.accent));
            }
        })
    }

    /// Glass with the statistics, over the text.
    fn above(&mut self, theme: &Theme, to_device: Affine) -> Picture {
        let body = &self.notes[self.selected].body;
        let words = body.split_whitespace().count();
        let label = format!("{words} từ, {} ký tự", body.chars().count());
        let label = self.typesetter.layout(&label, 13.0, f32::INFINITY);
        let footer = self.footer();
        self.record(to_device, |c| {
            let shape = RRect::uniform(footer, 0.0);
            c.filter_backdrop(&shape, &[Filter::Blur(9.0), Filter::saturate(1.6)]);
            c.draw_rect(footer, &Paint::fill(theme.glass));
            let line = Rect::from_xywh(footer.left, footer.top, footer.width(), 1.0);
            c.draw_rect(line, &Paint::fill(theme.line));
            let place = Point::new(footer.left + MARGIN, footer.top + 12.0);
            label.draw(c, place, &Paint::fill(theme.faint));
        })
    }
}

// ---- Icons, for a square of 18 pixels

fn icon(draw: impl FnOnce(&mut PathBuilder)) -> Path {
    let mut builder = PathBuilder::new();
    draw(&mut builder);
    builder.finish(FillRule::NonZero)
}

fn plus() -> Path {
    icon(|b| {
        b.move_to(Point::new(7.0, 1.0))
            .line_to(Point::new(7.0, 13.0));
        b.move_to(Point::new(1.0, 7.0))
            .line_to(Point::new(13.0, 7.0));
    })
}

fn moon() -> Path {
    let p = Point::new;
    icon(|b| {
        b.move_to(p(15.5, 11.0))
            .cubic_to(p(13.0, 12.5), p(7.0, 11.5), p(7.0, 2.5))
            .cubic_to(p(1.5, 4.0), p(1.0, 9.5), p(3.5, 12.8))
            .cubic_to(p(6.5, 16.5), p(13.0, 16.5), p(15.5, 11.0))
            .close();
    })
}

fn sun() -> Path {
    icon(|b| {
        b.add_rrect(&RRect::uniform(Rect::from_xywh(5.5, 5.5, 7.0, 7.0), 3.5));
        for i in 0..8 {
            let (sin, cos) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
            let at = |r: f32| Point::new(9.0 + r * cos, 9.0 + r * sin);
            b.move_to(at(6.5)).line_to(at(8.5));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(body: &str) -> App {
        App::new(vec![
            Note {
                title: "A".into(),
                body: body.into(),
            },
            Note {
                title: "B".into(),
                body: "second".into(),
            },
        ])
    }

    fn body(app: &App) -> &str {
        &app.notes[app.selected].body
    }

    #[test]
    fn typing_replaces_the_selection() {
        let mut app = app("one two");
        app.key(Key::End, false);
        app.typed(" ba");
        assert_eq!(body(&app), "one two ba");
        app.select_all();
        app.typed("mới");
        assert_eq!(body(&app), "mới");
        app.key(Key::Backspace, false);
        assert_eq!(body(&app), "mớ");
        app.key(Key::Home, false);
        app.key(Key::Right, true);
        assert_eq!(app.selected_text(), "m");
        app.key(Key::Delete, false);
        assert_eq!(body(&app), "ớ");
    }

    #[test]
    fn unfinished_input_is_shown_but_not_stored() {
        let mut app = app("x");
        app.composing("vie");
        assert_eq!((body(&app), app.shown_body().as_str()), ("x", "viex"));
        // Keys go to the input method now.
        app.key(Key::Delete, false);
        app.typed("viê");
        assert_eq!(body(&app), "viêx");
        assert_eq!(app.shown_body(), "viêx");
    }

    #[test]
    fn clicks_go_to_what_is_drawn_there() {
        let mut app = app("hello world");
        app.pointer_moved(Point::new(100.0, HEADER + ROW + 10.0));
        app.pressed(false);
        app.released();
        assert_eq!(app.selected, 1);
        // Far right of the only line: the end of the text.
        app.pointer_moved(Point::new(900.0, 110.0));
        app.pressed(false);
        assert_eq!(app.cursor, "second".len());
        // Dragging selects.
        app.pointer_moved(Point::new(SIDEBAR + 1.0, 110.0));
        assert_eq!(app.selected_text(), "second");
    }

    #[test]
    fn the_cursor_stays_in_view() {
        let mut app = app(&"line\n".repeat(200));
        for _ in 0..150 {
            app.key(Key::Down, false);
            let cursor = app.cursor_rect();
            assert!(cursor.top >= 0.0 && cursor.bottom <= app.size.1 - FOOTER);
        }
        assert!(app.text_scroll > 1000.0);
    }
}
