//! Lays out paragraphs: fonts, line breaks, and where a cursor can stand. This is what a
//! program needs between a string and `Canvas::draw_glyphs`.

use std::{collections::HashMap, ops::Range, rc::Rc};

use pwart::{
    Canvas, Paint, Point, Rect,
    text::{ShapeOptions, ShapedText},
};
use pwart_host::SystemFonts;

/// Shapes words, and remembers them: most stay the same from one key press to the next.
#[derive(Default)]
pub struct Typesetter {
    fonts: SystemFonts,
    words: HashMap<(String, u32), Rc<Word>>,
}

/// Up to and including the space behind it.
struct Word {
    /// One for each font that is needed, with their text.
    pieces: Vec<(ShapedText, String)>,
    advance: f32,
    /// Without the space.
    visible_advance: f32,
}

/// Words are forgotten all at once when there are more than this.
const MAX_WORDS: usize = 20_000;

pub struct TextLayout {
    lines: Vec<Line>,
    size: f32,
    pub line_height: f32,
}

struct Line {
    /// Bytes of the text, without the line break.
    range: Range<usize>,
    pieces: Vec<Piece>,
    width: f32,
}

struct Piece {
    word: Rc<Word>,
    /// Index into the pieces of the word.
    index: usize,
    x: f32,
    /// Byte index in the text.
    start: usize,
}

impl Piece {
    fn shaped(&self) -> &(ShapedText, String) {
        &self.word.pieces[self.index]
    }
}

impl Typesetter {
    /// Breaks lines at spaces, and only where they are wider than `width`.
    pub fn layout(&mut self, text: &str, size: f32, width: f32) -> TextLayout {
        let mut lines = Vec::new();
        let mut start = 0;
        for paragraph in text.split('\n') {
            let mut line = Line::at(start);
            let mut index = start;
            for word in paragraph.split_inclusive(' ') {
                let shaped = self.word(word, size);
                if line.width > 0.0 && line.width + shaped.visible_advance > width {
                    lines.push(std::mem::replace(&mut line, Line::at(index)));
                }
                line.add(&shaped, index);
                index += word.len();
                line.range.end = index;
            }
            lines.push(line);
            start = index + 1;
        }
        TextLayout {
            lines,
            size,
            line_height: (size * 1.5).round(),
        }
    }

    /// A single line that ends in dots if it is too long.
    pub fn label(&mut self, text: &str, size: f32, width: f32) -> TextLayout {
        let whole = self.layout(text, size, f32::INFINITY);
        if whole.width() <= width {
            return whole;
        }
        let mut end = whole.index_at(Point::new(width - size, 0.0));
        loop {
            let short = format!("{}…", text[..end].trim_end());
            let layout = self.layout(&short, size, f32::INFINITY);
            if layout.width() <= width || end == 0 {
                return layout;
            }
            end = previous(text, end);
        }
    }

    fn word(&mut self, word: &str, size: f32) -> Rc<Word> {
        let key = (word.to_string(), size.to_bits());
        if let Some(known) = self.words.get(&key) {
            return known.clone();
        }
        if self.words.len() > MAX_WORDS {
            self.words.clear();
        }
        let mut pieces = Vec::new();
        // The space behind a word is on its right, even if the word goes from right to left.
        let (visible, space) = word.split_at(word.trim_end().len());
        let parts = [visible, space].into_iter().filter(|part| !part.is_empty());
        let parts: Vec<_> = parts.flat_map(|part| self.fonts.itemize(part)).collect();
        for (face, piece) in parts {
            if let Ok(shaped) = face.shape(piece, size, &ShapeOptions::default()) {
                pieces.push((shaped, piece.to_string()));
            }
        }
        let advance = pieces.iter().map(|(shaped, _)| shaped.advance).sum();
        let last = pieces.last();
        let space = last.filter(|(_, text)| text.trim_end().is_empty());
        let space = space.map_or(0.0, |(shaped, _)| shaped.advance);
        let shaped = Rc::new(Word {
            pieces,
            advance,
            visible_advance: advance - space,
        });
        self.words.insert(key, shaped.clone());
        shaped
    }
}

impl Line {
    fn at(start: usize) -> Self {
        Self {
            range: start..start,
            pieces: Vec::new(),
            width: 0.0,
        }
    }

    fn add(&mut self, word: &Rc<Word>, start: usize) {
        let (mut x, mut start) = (self.width, start);
        for (index, (shaped, text)) in word.pieces.iter().enumerate() {
            self.pieces.push(Piece {
                word: word.clone(),
                index,
                x,
                start,
            });
            x += shaped.advance;
            start += text.len();
        }
        self.width += word.advance;
    }

    fn x_of(&self, index: usize) -> f32 {
        let piece = self.pieces.iter().rev().find(|p| p.start <= index);
        piece.map_or(0.0, |piece| {
            let (shaped, text) = piece.shaped();
            piece.x + shaped.position_of(text, index - piece.start)
        })
    }

    fn index_at(&self, x: f32) -> usize {
        let piece = self.pieces.iter().rev().find(|p| p.x <= x);
        let index = piece.map_or(self.range.start, |piece| {
            let (shaped, text) = piece.shaped();
            piece.start + shaped.index_at(text, x - piece.x)
        });
        index.min(self.range.end)
    }
}

impl TextLayout {
    pub fn width(&self) -> f32 {
        self.lines.iter().map(|l| l.width).fold(0.0, f32::max)
    }

    pub fn height(&self) -> f32 {
        self.lines.len() as f32 * self.line_height
    }

    /// `origin` is the top left corner.
    pub fn draw(&self, canvas: &mut Canvas, origin: Point, paint: &Paint) {
        // Leaves the same space above and below the letters of most fonts.
        let baseline = (self.line_height + self.size * 0.7) / 2.0;
        for (row, line) in self.lines.iter().enumerate() {
            let y = origin.y + row as f32 * self.line_height + baseline;
            for piece in &line.pieces {
                let run = &piece.shaped().0.run;
                canvas.draw_glyphs(run, Point::new(origin.x + piece.x, y), paint);
            }
        }
    }

    fn line_of(&self, index: usize) -> usize {
        let after = self.lines.partition_point(|l| l.range.start <= index);
        after.saturating_sub(1)
    }

    /// Where the cursor stands, relative to the origin.
    pub fn cursor(&self, index: usize) -> Rect {
        let row = self.line_of(index);
        let x = self.lines[row].x_of(index);
        Rect::from_xywh(x, row as f32 * self.line_height, 2.0, self.line_height)
    }

    pub fn index_at(&self, p: Point) -> usize {
        let last = self.lines.len() - 1;
        let row = (p.y / self.line_height).max(0.0) as usize;
        self.lines[row.min(last)].index_at(p.x)
    }

    /// What to highlight for a range. Usually one rect for each line, but words from right to
    /// left can leave gaps.
    pub fn rects_of(&self, range: Range<usize>) -> Vec<Rect> {
        let mut rects: Vec<Rect> = Vec::new();
        for (row, line) in self.lines.iter().enumerate() {
            if range.start > line.range.end || range.end <= line.range.start {
                continue;
            }
            let mut spans = Vec::new();
            for piece in &line.pieces {
                let (shaped, text) = piece.shaped();
                let start = range.start.max(piece.start);
                let end = range.end.min(piece.start + text.len());
                if start < end {
                    let x_of = |index| piece.x + shaped.position_of(text, index - piece.start);
                    let (a, b) = (x_of(start), x_of(end));
                    // The start is on the right in words from right to left.
                    spans.push((a.min(b), a.max(b)));
                }
            }
            // A selected line break shows as a bit of extra space.
            if range.end > line.range.end {
                spans.push((line.width, line.width + 6.0));
            }
            let top = row as f32 * self.line_height;
            let first = rects.len();
            for (left, right) in spans {
                match rects[first..].last_mut() {
                    // Rounding must not leave a gap between two words.
                    Some(last) if left <= last.right + 0.01 => last.right = right,
                    _ => rects.push(Rect::from_ltrb(left, top, right, top + self.line_height)),
                }
            }
        }
        rects
    }
}

/// The place before this one where a cursor can stand.
pub fn previous(text: &str, index: usize) -> usize {
    let mut before = text[..index].char_indices().rev();
    before.find(|(_, c)| !is_mark(*c)).map_or(0, |(i, _)| i)
}

pub fn next(text: &str, index: usize) -> usize {
    let mut after = text[index..].char_indices().skip(1);
    after
        .find(|(_, c)| !is_mark(*c))
        .map_or(text.len(), |(i, _)| index + i)
}

/// Part of the character before.
fn is_mark(c: char) -> bool {
    matches!(
        u32::from(c),
        0x300..=0x36f | 0x200d | 0xfe00..=0xfe0f | 0x1f3fb..=0x1f3ff
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_step_over_whole_letters() {
        let text = "e\u{302}\u{301}x";
        assert_eq!(next(text, 0), 5);
        assert_eq!(previous(text, 5), 0);
        assert_eq!((next(text, 5), previous(text, 0)), (6, 0));
    }

    #[test]
    fn every_place_in_a_text_is_found_again() {
        let mut typesetter = Typesetter::default();
        let text = "Tiếng Việt có dấu,\nand a second paragraph that is long enough to wrap\n\nend";
        let layout = typesetter.layout(text, 16.0, 120.0);
        assert!(layout.lines.len() > 6);
        let mut index = 0;
        loop {
            let cursor = layout.cursor(index);
            let found = layout.index_at(Point::new(cursor.left, cursor.top + 5.0));
            assert_eq!(found, index, "{:?}", &text[index..]);
            if index == text.len() {
                break;
            }
            index = next(text, index);
        }
    }

    #[test]
    fn selections_cover_words_in_both_directions() {
        let mut typesetter = Typesetter::default();
        let text = "ab שלום cd\nx";
        let layout = typesetter.layout(text, 16.0, f32::INFINITY);
        let width = layout.lines[0].width;
        let all = layout.rects_of(0..text.len());
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].left, all[0].right), (0.0, width + 6.0));
        // The first half of the word is its right half.
        let word = text.find('ש').unwrap();
        let half = layout.rects_of(word..word + 4);
        let whole = layout.rects_of(word..word + 8);
        assert_eq!((half.len(), whole.len()), (1, 1));
        assert!(half[0].left > whole[0].left && half[0].left < half[0].right);
        assert_eq!(half[0].right, whole[0].right);
        // From "ab" into the word, there is a gap for the part that is not selected.
        assert_eq!(layout.rects_of(0..word + 4).len(), 2);
        assert_eq!(layout.rects_of(3..3).len(), 0);
    }

    #[test]
    fn lines_are_no_wider_than_asked_for() {
        let mut typesetter = Typesetter::default();
        let text = "one two three four five six seven eight nine ten ".repeat(5);
        let layout = typesetter.layout(&text, 14.0, 100.0);
        for line in &layout.lines {
            let last = line.pieces.last().unwrap();
            let space = last.word.advance - last.word.visible_advance;
            assert!(line.width - space <= 100.0);
        }
        let label = typesetter.label(&text, 14.0, 100.0);
        assert!(label.lines.len() == 1 && label.width() <= 100.0 && label.width() > 60.0);
    }
}
