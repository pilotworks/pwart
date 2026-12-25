//! Reads a font, breaks a text into lines, and draws them.
//!
//! pwart turns a piece of text into glyphs. Where lines end is up to the program, because
//! everyone wants it a little differently.
//!
//! `cargo run -p pwart --example text`

mod common;

use pwart::{
    Canvas, Color, Paint, Point, Rect,
    text::{FontError, FontFace, ShapeOptions, ShapedText},
};

const TEXT: &str = "Tiếng Việt có nhiều dấu, nên chữ phải được đặt đúng chỗ. pwart nhận \
                    các glyph đã có vị trí, và vẽ chúng bằng GPU.";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Keep this for as long as the text may be drawn again: it remembers all glyphs.
    let face = FontFace::from_bytes(ttf_noto_sans::REGULAR, 0)?;
    let (size, margin, width) = (24.0, 30.0, 520.0);
    let ink = Paint::solid(Color::from_rgba8(0x1f, 0x29, 0x37, 0xff));

    let mut canvas = Canvas::new();
    let metrics = face.metrics(size);
    let line_height = metrics.ascent + metrics.descent + metrics.line_gap;
    // Glyphs stand on the baseline, so the first one is below the margin.
    let mut baseline = margin + metrics.ascent;
    for line in lines(&face, TEXT, size, width - 2.0 * margin)? {
        canvas.draw_glyphs(&line.run, Point::new(margin, baseline), &ink);
        baseline += line_height;
    }

    // The last line, with everything that is needed to edit it.
    let text = "Con trỏ và vùng chọn";
    let line = shape(&face, text, size)?;
    let at = |word: &str| text.find(word).unwrap_or(0);
    let (start, end) = (at("vùng"), text.len());
    let selection = Rect::from_ltrb(
        margin + line.position_of(text, start),
        baseline - metrics.ascent,
        margin + line.position_of(text, end),
        baseline + metrics.descent,
    );
    canvas.draw_rect(
        selection,
        &Paint::solid(Color::from_rgba8(0xbf, 0xdb, 0xfe, 0xff)),
    );
    canvas.draw_glyphs(&line.run, Point::new(margin, baseline), &ink);
    let cursor = margin + line.position_of(text, at("và"));
    let cursor = Rect::from_xywh(cursor, selection.top, 2.0, selection.height());
    canvas.draw_rect(cursor, &ink);
    // The opposite: which character is at a place, such as that of a click.
    let clicked = line.index_at(text, 120.0);
    println!("120 pixels into the line is before {:?}", &text[clicked..]);

    let height = (baseline + metrics.descent + margin) as u32;
    common::save(
        "text.png",
        &canvas.finish(),
        width as u32,
        height,
        Color::WHITE,
    )
}

fn shape(face: &FontFace, text: &str, size: f32) -> Result<ShapedText, FontError> {
    face.shape(text, size, &ShapeOptions::default())
}

/// As many words in each line as fit. Real programs also need hyphens, languages without
/// spaces, and several fonts.
fn lines(face: &FontFace, text: &str, size: f32, width: f32) -> Result<Vec<ShapedText>, FontError> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let longer = if line.is_empty() {
            word.to_owned()
        } else {
            format!("{line} {word}")
        };
        if !line.is_empty() && shape(face, &longer, size)?.advance > width {
            lines.push(shape(face, &line, size)?);
            line = word.to_owned();
        } else {
            line = longer;
        }
    }
    if !line.is_empty() {
        lines.push(shape(face, &line, size)?);
    }
    Ok(lines)
}
