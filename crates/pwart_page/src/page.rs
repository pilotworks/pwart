//! All steps from a file to a picture.

use std::{
    cell::RefCell,
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    rc::Rc,
};

use pwart::{AlphaType, Canvas, Color, Image, Picture};

use crate::{
    boxes,
    html::Document,
    layout::{Fragment, Layout},
    paint, style,
    text::Typesetter,
};

pub struct Page {
    document: Document,
    /// Where images are.
    directory: PathBuf,
    images: RefCell<HashMap<String, Option<Image>>>,
    typesetter: Typesetter,
}

/// A page for a certain size of the window.
pub struct View {
    /// In device pixels.
    pub picture: Picture,
    /// Around the page, and below it.
    pub background: Color,
    /// In layout pixels.
    pub height: f32,
}

impl Page {
    pub fn open(path: &Path) -> io::Result<Self> {
        let source = std::fs::read(path)?;
        let directory = path.parent().unwrap_or(Path::new(""));
        Ok(Self::new(&String::from_utf8_lossy(&source), directory))
    }

    pub fn new(source: &str, directory: &Path) -> Self {
        Self {
            document: Document::parse(source),
            directory: directory.to_path_buf(),
            images: RefCell::default(),
            typesetter: Typesetter::default(),
        }
    }

    pub fn title(&self) -> &str {
        let title = self.document.texts_in("title").next();
        title.map_or("", str::trim)
    }

    /// `size` is that of the window, in layout pixels.
    pub fn view(&mut self, size: (f32, f32), scale: f32) -> View {
        self.typesetter.set_scale(scale);
        let root = self.lay_out(size);
        let height = root.height.max(size.1);
        let mut canvas = Canvas::new();
        canvas.scale(scale, scale);
        let background = paint::page(&mut canvas, &root, scale, (size.0, height));
        View {
            picture: canvas.finish(),
            background,
            height: root.height,
        }
    }

    pub fn lay_out(&mut self, size: (f32, f32)) -> Rc<Fragment> {
        // Everything again after every change of the size: styles can depend on it.
        let styles = style::compute(&self.document, size);
        let root = boxes::build(&self.document, &styles, &|source| self.image(source));
        let mut layout = Layout {
            typesetter: &mut self.typesetter,
        };
        layout.page(&root, size.0)
    }

    /// Only PNG files next to the page. Nothing is loaded from the network.
    fn image(&self, source: &str) -> Option<Image> {
        let mut images = self.images.borrow_mut();
        let load = || {
            let pixmap = pwart_testing::read_png(&self.directory.join(source)).ok()?;
            let pixels = pixmap.pixels().as_flattened().to_vec();
            let (width, height) = (pixmap.width(), pixmap.height());
            Image::from_rgba8(width, height, pixels, AlphaType::Premultiplied).ok()
        };
        let known = images.entry(source.to_string());
        known.or_insert_with(load).clone()
    }
}

#[cfg(test)]
mod tests {
    use pwart::{Point, Rect};

    use super::*;

    fn page(source: &str) -> Page {
        // Nothing here depends on fonts, which differ between computers.
        let reset = "<style>body { margin: 0 } div { height: 10px }</style>";
        Page::new(&format!("{reset}{source}"), Path::new("pages"))
    }

    fn collect(fragment: &Fragment, at: Point, rects: &mut Vec<Rect>) {
        let (width, height) = (fragment.width, fragment.height);
        // Marked with a border radius that does nothing else for empty boxes.
        if fragment.style.radii[0] == style::Length::Px(1.0) {
            rects.push(Rect::from_xywh(at.x, at.y, width, height));
        }
        let boxes = fragment.lines.iter().flat_map(|(origin, lines)| {
            let place = |p: Point| Point::new(p.x + origin.x, p.y + origin.y);
            lines.boxes.iter().map(move |(p, f)| (place(*p), f))
        });
        let children = fragment.children.iter().map(|(p, f)| (*p, f));
        for (position, child) in children.chain(boxes) {
            let at = Point::new(at.x + position.x, at.y + position.y);
            collect(child, at, rects);
        }
    }

    /// Left, top, width and height of all elements `<div class=x>` in a window that is
    /// 200 wide. The numbers in the tests are those that Chrome has.
    fn rects(source: &str) -> Vec<[f32; 4]> {
        let source = format!("<style>.x {{ border-radius: 1px }}</style>{source}");
        let root = page(&source).lay_out((200.0, 100.0));
        let mut rects = Vec::new();
        collect(&root, Point::new(0.0, 0.0), &mut rects);
        let array = |r: &Rect| [r.left, r.top, r.width(), r.height()];
        rects.iter().map(array).collect()
    }

    #[test]
    fn blocks_are_below_each_other() {
        let source = "<div class=x style='margin: 5px 10px'></div>\
            <div class=x style='width: 50%; margin: 0 auto; padding: 3px; border: 1px solid'>";
        assert_eq!(
            rects(source),
            [[10.0, 5.0, 180.0, 10.0], [46.0, 20.0, 108.0, 18.0]]
        );
        let limits = "<div class=x style='max-width: 50px; min-height: 20px'></div>\
            <div class=x style='box-sizing: border-box; width: 60px; padding: 10px'></div>";
        assert_eq!(
            rects(limits),
            [[0.0, 0.0, 50.0, 20.0], [0.0, 20.0, 60.0, 20.0]]
        );
    }

    #[test]
    fn margins_overlap() {
        // Between neighbors, the larger one counts.
        let source =
            "<div style='margin-bottom: 20px'></div><div class=x style='margin-top: 15px'>";
        assert_eq!(rects(source)[0][1], 30.0);
        // Negative ones are added.
        let source =
            "<div style='margin-bottom: 20px'></div><div class=x style='margin-top: -5px'>";
        assert_eq!(rects(source)[0][1], 25.0);
        // Those of the first and the last child are outside of the parent,
        let source = "<section class=x><div style='margin: 7px 0'></div></section><div class=x>";
        assert_eq!(
            rects(source),
            [[0.0, 7.0, 200.0, 10.0], [0.0, 24.0, 200.0, 10.0]]
        );
        // unless something is between them.
        let source = "<section class=x style='padding: 1px 0'><div style='margin: 7px 0'></div>";
        assert_eq!(rects(source), [[0.0, 0.0, 200.0, 26.0]]);
        // They also overlap through empty boxes.
        let source =
            "<div></div><p style='margin: 8px 0'></p><div class=x style='margin-top: 3px'>";
        assert_eq!(rects(source)[0][1], 18.0);
    }

    #[test]
    fn flex_items_share_the_space() {
        let row = |style: &str, items: &[&str]| {
            let item = |s: &&str| format!("<div class=x style='{s}'></div>");
            let items: String = items.iter().map(item).collect();
            rects(&format!(
                "<section style='display: flex; {style}'>{items}</section>"
            ))
        };
        let xw = |rects: Vec<[f32; 4]>| -> Vec<_> { rects.iter().map(|r| (r[0], r[2])).collect() };
        assert_eq!(
            xw(row("gap: 20px", &["flex: 1", "flex: 2"])),
            [(0.0, 60.0), (80.0, 120.0)]
        );
        // The limit of one item gives more to the others.
        assert_eq!(
            xw(row("", &["flex: 1; max-width: 40px", "flex: 1", "flex: 1"])),
            [(0.0, 40.0), (40.0, 80.0), (120.0, 80.0)]
        );
        // Shrinks in proportion to the size.
        assert_eq!(
            xw(row("", &["width: 100px", "width: 300px"])),
            [(0.0, 50.0), (50.0, 150.0)]
        );
        assert_eq!(
            xw(row("justify-content: space-between", &["width: 20px"; 3])),
            [(0.0, 20.0), (90.0, 20.0), (180.0, 20.0)]
        );
        assert_eq!(
            xw(row("", &["width: 20px", "width: 20px; margin-left: auto"])),
            [(0.0, 20.0), (180.0, 20.0)]
        );
        // Across: stretched, centered, and in a new row.
        let boxes = row(
            "flex-wrap: wrap; align-items: center; gap: 5px",
            &["width: 90px; height: 30px", "width: 90px", "width: 90px"],
        );
        assert_eq!(boxes[1], [95.0, 10.0, 90.0, 10.0]);
        assert_eq!(boxes[2], [0.0, 35.0, 90.0, 10.0]);
        let boxes = row("height: 50px", &["width: 10px; height: auto"]);
        assert_eq!(boxes, [[0.0, 0.0, 10.0, 50.0]]);
        let boxes = row(
            "flex-direction: column; height: 60px",
            &["", "flex: 1", "align-self: center; width: 20px"],
        );
        assert_eq!(boxes[1], [0.0, 10.0, 200.0, 40.0]);
        assert_eq!(boxes[2], [90.0, 50.0, 20.0, 10.0]);
    }

    #[test]
    fn boxes_wrap_like_words() {
        let square = "<div class=x style='display: inline-block; width: 90px'></div>";
        let source = format!(
            "<section style='font-size: 0; text-align: right'>{}</section>",
            square.repeat(3)
        );
        let boxes = rects(&source);
        assert_eq!(
            (boxes[0][0], boxes[1][0], boxes[2][0]),
            (20.0, 110.0, 110.0)
        );
        assert!(boxes[0][1] == boxes[1][1] && boxes[2][1] >= boxes[0][1] + 10.0);
    }

    fn example() -> String {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/pages/example.html");
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn the_example_is_drawn() {
        let mut page = Page::new(&example(), Path::new("pages"));
        assert_eq!(page.title(), "Đi bộ quanh hồ Gươm");
        let view = page.view((400.0, 300.0), 1.0);
        let image = pwart::raster::render(&view.picture, 400, 300, Some(view.background));
        assert_eq!(image.pixel(2, 2), [255; 4]);
        assert_eq!(view.background, Color::from_rgba8(0xf6, 0xf4, 0xef, 0xff));
        // Narrower windows make longer pages.
        assert!(view.height > page.view((1000.0, 300.0), 1.0).height);
    }

    /// Whatever is in a file, the program shows something.
    #[test]
    fn broken_pages_do_no_harm() {
        let example = example();
        let characters: Vec<char> = example.chars().collect();
        let mut seed = 1_u32;
        let mut random = |limit: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as usize % limit
        };
        let splices = [
            "", "<", ">", "{", "}", "'", "</div>", "<ul>", "-9e9px", "NaN", "0", "%", "đ",
        ];
        for _ in 0..40 {
            let mut source = characters.clone();
            for _ in 0..30 {
                let start = random(source.len());
                let end = (start + random(20)).min(source.len());
                source.splice(start..end, splices[random(splices.len())].chars());
            }
            let source: String = source.into_iter().collect();
            let size = [(0.0, 0.0), (320.0, 200.0), (5000.0, 10.0)][random(3)];
            let view = Page::new(&source, Path::new("pages")).view(size, 1.0);
            assert!(view.height.is_finite());
        }
        let deep = "<div style='display:flex;padding:1px'><b>".repeat(20_000);
        assert!(page(&deep).view((300.0, 300.0), 1.0).height.is_finite());
        for source in [
            "", "<", "</", "<a", "<a b", "<a b=", "<a b='", "<!--", "<style>", "&#;",
        ] {
            page(source).view((300.0, 300.0), 1.0);
        }
    }
}
