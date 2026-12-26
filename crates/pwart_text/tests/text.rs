use pwart_core::{Color, PathElement, Point, PositionedGlyph};
use pwart_text::{Direction, FontError, FontFace, ShapeOptions, ShapedText};

fn noto() -> FontFace {
    FontFace::from_bytes(ttf_noto_sans::REGULAR, 0).unwrap()
}

fn shape(face: &FontFace, text: &str) -> ShapedText {
    face.shape(text, 16.0, &ShapeOptions::default()).unwrap()
}

#[test]
fn composed_and_decomposed_vietnamese_shape_the_same() {
    let face = noto();
    let composed = shape(&face, "Tiếng Việt: ẫ ợ ỹ");
    let decomposed = shape(
        &face,
        "Tie\u{302}\u{301}ng Vie\u{323}\u{302}t: a\u{302}\u{303} o\u{31b}\u{323} y\u{303}",
    );
    assert_eq!(composed.run, decomposed.run);
    assert_eq!(composed.advance, decomposed.advance);
    assert!(!composed.has_missing_glyphs());
    // The clusters still point into the text that was passed in.
    assert_ne!(composed.clusters, decomposed.clusters);
}

/// There are no single characters for these, so the font has to place the marks.
/// The numbers are in font units and come from the tables of the font.
#[test]
fn marks_without_a_composed_form_are_placed_by_the_font() {
    let face = noto();
    let offsets = |text| {
        let shaped = face.shape(text, 2048.0, &ShapeOptions::default()).unwrap();
        let glyphs = shaped.run.glyphs.iter();
        let offsets: Vec<_> = glyphs.map(|g| (g.offset.x, g.offset.y)).collect();
        (offsets, shaped.advances, shaped.clusters)
    };
    let (positions, advances, clusters) = offsets("q\u{303}");
    // The letter is 1260 wide, and the mark goes back by 61.
    assert_eq!(positions, [(0.0, 0.0), (1199.0, 0.0)]);
    assert_eq!(advances, [1260.0, 0.0]);
    assert_eq!(clusters, [0, 0]);

    // The second mark sits on top of the first. Up is negative.
    let (positions, ..) = offsets("x\u{302}\u{301}");
    let [_, (_, first), (_, second)] = positions[..] else {
        panic!("expected three glyphs");
    };
    assert_eq!(first, 0.0);
    assert!(second < -200.0, "{second}");
}

#[test]
fn kerning_can_be_turned_off() {
    let face = noto();
    let kerned = shape(&face, "AVAVAV");
    let options = ShapeOptions {
        features: vec![(*b"kern", 0)],
        ..Default::default()
    };
    let loose = face.shape("AVAVAV", 16.0, &options).unwrap();
    assert!(kerned.advance < loose.advance - 1.0);
}

#[test]
fn positions_scale_with_the_size() {
    let face = noto();
    let small = shape(&face, "Scale");
    let large = face
        .shape("Scale", 160.0, &ShapeOptions::default())
        .unwrap();
    assert!((large.advance - 10.0 * small.advance).abs() < 0.01);
    let sum: f32 = small.advances.iter().sum();
    assert!((sum - small.advance).abs() < 0.001);
    assert_eq!(small.run.glyphs[0].offset, Point::new(0.0, 0.0));
}

#[test]
fn right_to_left_text_is_reversed() {
    let options = ShapeOptions {
        direction: Some(Direction::RightToLeft),
        ..Default::default()
    };
    let shaped = noto().shape("abc", 16.0, &options).unwrap();
    assert_eq!(shaped.clusters, [2, 1, 0]);
}

#[test]
fn missing_characters_are_reported() {
    let face = noto();
    assert!(face.has_char('ẫ') && !face.has_char('漢'));
    assert!(shape(&face, "漢").has_missing_glyphs());
}

#[test]
fn outlines_use_em_units_with_y_down() {
    let face = noto();
    let glyph = shape(&face, "H").run.glyphs[0].id;
    let path = face.font().outline(glyph).unwrap();
    for element in path.elements() {
        if let PathElement::MoveTo(p) | PathElement::LineTo(p) = element {
            assert!(
                (0.0..1.0).contains(&p.x) && (-0.8..=0.0).contains(&p.y),
                "{p:?}"
            );
        }
    }
    // Asking again gives the same path, so renderers recognize it.
    assert_eq!(face.font().outline(glyph), Some(path));
    let space = shape(&face, " ").run.glyphs[0].id;
    assert_eq!(face.font().outline(space), None);
}

#[test]
fn metrics_are_positive_and_scale() {
    let metrics = noto().metrics(100.0);
    assert!((80.0..130.0).contains(&metrics.ascent), "{metrics:?}");
    assert!((15.0..45.0).contains(&metrics.descent), "{metrics:?}");
    assert!(
        (1.0..20.0).contains(&metrics.underline_offset),
        "{metrics:?}"
    );
    assert!(
        (1.0..20.0).contains(&metrics.underline_thickness),
        "{metrics:?}"
    );
}

#[test]
fn emoji_come_as_images_close_to_the_wanted_size() {
    // Three strikes of 16, 64 and 128 pixels.
    let face = FontFace::from_bytes(font_test_data::CBDT, 0).unwrap();
    let image = |size| face.font().image(3, size).unwrap();
    for size in [5.0, 9.0, 16.0, 20.0, 33.0, 64.0, 100.0, 128.0] {
        // Pixels per em of the image that was chosen.
        let resolution = 1.0 / image(size).transform.a;
        assert!(
            resolution >= size && resolution < 2.0 * size.max(8.0) + 64.0,
            "{size}: {resolution}"
        );
        assert!(resolution < 2.0 * size || resolution == 16.0 || size > 16.0);
    }
    assert_eq!(image(20.0), image(21.0));
    // Sits on the baseline, like a letter.
    let glyph = image(128.0);
    let top = glyph.transform.map_point(Point::new(0.0, 0.0)).y;
    let height = glyph.image.height() as f32;
    let bottom = glyph.transform.map_point(Point::new(0.0, height)).y;
    assert!(top < -0.5 && bottom.abs() < 0.3, "{top} {bottom}");
}

/// The font says that its images stand on the baseline, but macOS does not.
#[test]
#[cfg(target_os = "macos")]
fn emoji_of_apple_are_as_low_as_in_browsers() {
    let data = std::fs::read("/System/Library/Fonts/Apple Color Emoji.ttc").unwrap();
    let face = FontFace::from_bytes(data, 0).unwrap();
    let glyph = shape(&face, "\u{1f600}").run.glyphs[0].id;
    for size in [13.0, 32.0, 200.0] {
        let found = face.font().image(glyph, size).unwrap();
        let height = found.image.height() as f32;
        let bottom = found.transform.map_point(Point::new(0.0, height)).y;
        assert!((bottom - 0.125).abs() < 1e-3, "{size}: {bottom}");
    }
}

#[test]
fn fonts_without_color_have_no_images() {
    let face = noto();
    assert_eq!(face.font().image(36, 16.0), None);
}

#[test]
fn garbage_is_an_error() {
    for data in [&b""[..], b"not a font", &ttf_noto_sans::REGULAR[..100]] {
        assert_eq!(
            FontFace::from_bytes(data, 0).unwrap_err(),
            FontError::Unsupported
        );
    }
    let missing = FontFace::from_bytes(ttf_noto_sans::REGULAR, 3);
    assert_eq!(missing.unwrap_err(), FontError::Unsupported);
}

/// Fonts from the web are untrusted. Damaged ones may look wrong, but nothing
/// may panic or hang.
#[test]
fn damaged_fonts_never_panic() {
    let mut state = 1_u64;
    let mut random = move |n: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) as usize % n
    };
    let fonts = [
        ttf_noto_sans::REGULAR,
        font_test_data::CBDT,
        font_test_data::NOTO_HANDWRITING_SBIX,
    ];
    for round in 0..300 {
        let mut data = fonts[round % fonts.len()].to_vec();
        for _ in 0..1 + random(20) {
            // Mostly in the headers, where damage has more effect.
            let limit = if random(2) == 0 { 2000 } else { data.len() };
            let position = random(limit.min(data.len()));
            data[position] = random(256) as u8;
        }
        if random(4) == 0 {
            data.truncate(random(data.len()));
        }
        let Ok(face) = FontFace::from_bytes(data, 0) else {
            continue;
        };
        face.metrics(16.0);
        if let Ok(shaped) = face.shape("Tiếng Việt ✍ q\u{303}", 16.0, &ShapeOptions::default())
        {
            for glyph in shaped.run.glyphs.iter() {
                face.font().outline(glyph.id);
                face.font().image(glyph.id, 16.0);
            }
        }
        for glyph in 0..4 {
            face.font().image(glyph, 20.0);
        }
    }
}

#[test]
fn cursors_find_their_place_in_shaped_text() {
    for text in ["Tiếng Việt", "e\u{302}\u{301}x ffi", "a"] {
        let shaped = shape(&noto(), text);
        let mut last = -1.0;
        for (index, c) in text.char_indices() {
            if ('\u{300}'..'\u{370}').contains(&c) {
                continue;
            }
            let x = shaped.position_of(text, index);
            assert!(x > last, "{text:?} at {index}: {x}");
            assert_eq!(shaped.index_at(text, x + 0.1), index, "{text:?}");
            last = x;
        }
        assert_eq!(shaped.position_of(text, text.len()), shaped.advance);
        assert_eq!(shaped.index_at(text, f32::MAX), text.len());
        assert_eq!(shaped.index_at(text, -5.0), 0);
        assert_eq!(shaped.index_at(text, f32::NAN), 0);
    }
}

#[test]
fn cursors_find_their_place_in_text_from_right_to_left() {
    // The font has no such letters, but its empty boxes are as wide as any other glyph.
    // Several letters, one letter, and letters with marks.
    for text in ["שלום", "ש", "ب", "שָׁלוֹם", "بِسْمِ"] {
        let shaped = shape(&noto(), text);
        assert_eq!(shaped.direction, Direction::RightToLeft);
        let mut last = shaped.advance + 1.0;
        for (index, c) in text.char_indices() {
            if ('\u{591}'..='\u{5c7}').contains(&c) || ('\u{64b}'..='\u{65f}').contains(&c) {
                continue;
            }
            let x = shaped.position_of(text, index);
            assert!(x < last, "{text:?} at {index}: {x}");
            assert_eq!(shaped.index_at(text, x - 0.1), index, "{text:?}");
            last = x;
        }
        assert_eq!(shaped.position_of(text, 0), shaped.advance);
        assert!(shaped.position_of(text, text.len()) < 0.001);
        assert_eq!(shaped.index_at(text, f32::MAX), 0);
        assert_eq!(shaped.index_at(text, -5.0), text.len());
    }
}

/// Lam and alef are always drawn as one glyph. The lam is read first, so it is on the right.
#[test]
fn ligatures_from_right_to_left_are_divided_from_the_right() {
    let mut shaped = shape(&noto(), "ש");
    (shaped.advance, shaped.advances) = (10.0, vec![10.0]);
    let text = "لا";
    let positions = [0, 2, 4].map(|index| shaped.position_of(text, index));
    assert_eq!(positions, [10.0, 5.0, 0.0]);
    let indices = [9.0, 6.0, 1.0].map(|x| shaped.index_at(text, x));
    assert_eq!(indices, [0, 2, 4]);
}

/// The direction may also be forced on letters that are usually read the other way.
#[test]
fn cursors_follow_the_direction_that_was_asked_for() {
    let options = ShapeOptions {
        direction: Some(Direction::RightToLeft),
        ..ShapeOptions::default()
    };
    let shaped = noto().shape("a", 16.0, &options).unwrap();
    assert_eq!(shaped.position_of("a", 0), shaped.advance);
    assert_eq!(shaped.position_of("a", 1), 0.0);
}

#[test]
fn only_letters_below_the_baseline_interrupt_an_underline() {
    let text = "agile";
    let shaped = noto().shape(text, 100.0, &ShapeOptions::default()).unwrap();
    let found = shaped.run.intercepts(8.0, 14.0);
    let (left, right) = (shaped.position_of(text, 1), shaped.position_of(text, 2));
    assert_eq!(found.len(), 1);
    assert!(left < found[0].start && found[0].end < right, "{found:?}");
    assert!(found[0].end - found[0].start > 0.5 * (right - left));
}

#[test]
fn axes_change_outlines_and_advances() {
    let face = FontFace::from_bytes(font_test_data::CANTARELL_VF_TRIMMED, 0).unwrap();
    let axes = face.axes();
    assert_eq!(axes.len(), 1);
    assert_eq!(&axes[0].tag, b"wght");
    let bold = face.with_variations(&[(*b"wght", axes[0].max)]);
    assert_ne!(bold.font(), face.font());
    let (a, b) = (shape(&face, "l"), shape(&bold, "l"));
    let glyph = a.run.glyphs[0].id;
    let width = |face: &FontFace| face.font().outline(glyph).unwrap().bounds().width();
    assert!(width(&bold) > 1.2 * width(&face));
    assert!(b.advance > a.advance);
}

#[test]
fn strange_axis_values_are_limited_or_ignored() {
    let face = FontFace::from_bytes(font_test_data::CANTARELL_VF_TRIMMED, 0).unwrap();
    let max = face.axes()[0].max;
    let width = |values: &[([u8; 4], f32)]| shape(&face.with_variations(values), "lijk").advance;
    assert_eq!(width(&[(*b"wght", 1e9)]), width(&[(*b"wght", max)]));
    assert_eq!(width(&[(*b"wght", f32::NAN)]), width(&[]));
    assert_eq!(width(&[(*b"nope", 5.0)]), width(&[]));
    // Changes do not add up.
    let again = face
        .with_variations(&[(*b"wght", max)])
        .with_variations(&[]);
    assert_eq!(shape(&again, "lijk").advance, shape(&face, "lijk").advance);
}

#[test]
fn fonts_without_axes_or_colors_stay_as_they_are() {
    let face = noto();
    assert!(face.axes().is_empty());
    assert_eq!(face.palette_count(), 0);
    let same = face.with_variations(&[(*b"wght", 900.0)]).with_palette(3);
    assert_eq!(shape(&same, "Việt").advance, shape(&face, "Việt").advance);
    assert!(face.font().picture(40, Color::BLACK).is_none());
}

/// Two solid colors on top of each other, in the oldest version of the format.
#[test]
fn color_glyphs_use_the_palette_and_the_color_of_the_text() {
    let face = FontFace::from_bytes(font_test_data::COLRV0V1_VARIABLE, 0).unwrap();
    let glyph = shape(&face, "\u{f0b00}").run.glyphs[0].id;
    let red = Color::new(1.0, 0.0, 0.0, 1.0);
    let picture = |color| face.font().picture(glyph, color).unwrap();
    assert_ne!(picture(red).paints(), picture(Color::BLACK).paints());
    // Cached, so its paths and masks are found again.
    assert!(picture(red).is_same(&picture(red)));
    let missing = shape(&face, "\u{f1100}").run.glyphs[0].id;
    assert!(
        face.font().picture(missing, red).is_none(),
        "refers to itself"
    );
}

#[test]
fn slanted_glyphs_lean_around_the_baseline() {
    let face = noto();
    let slanted = face.with_slant(FontFace::ITALIC_ANGLE);
    assert_ne!(slanted.font(), face.font());
    // An accent that is placed on its own, high above the baseline.
    let (a, b) = (
        shape(&face, "x\u{302}\u{300}"),
        shape(&slanted, "x\u{302}\u{300}"),
    );
    assert_eq!((a.advance, &a.advances), (b.advance, &b.advances));
    assert!(a.run.glyphs.iter().any(|glyph| glyph.offset.y < -1.0));
    let size = a.run.size;
    for (a, b) in a.run.glyphs.iter().zip(b.run.glyphs.iter()) {
        let points = |face: &FontFace, glyph: &PositionedGlyph| -> Vec<Point> {
            let path = face.font().outline(glyph.id).unwrap();
            let points = path.elements().iter().filter_map(|element| match element {
                PathElement::MoveTo(p) | PathElement::LineTo(p) => Some(*p),
                _ => None,
            });
            let place = |p: Point| {
                let Point { x, y } = glyph.offset;
                Point::new(p.x * size + x, p.y * size + y)
            };
            points.map(place).collect()
        };
        for (p, q) in points(&face, a).into_iter().zip(points(&slanted, b)) {
            assert_eq!(p.y, q.y);
            assert!((q.x - (p.x - p.y / 4.0)).abs() < 1e-3, "{p:?} {q:?}");
        }
    }
}

#[test]
fn slants_are_kept_replaced_and_limited() {
    let face = noto();
    let glyph = shape(&face, "l").run.glyphs[0].id;
    // The top of the letter. Its bottom stays where it is.
    let right = |face: &FontFace| face.font().outline(glyph).unwrap().bounds().right;
    let slanted = face.with_slant(0.5);
    assert!(right(&slanted) > right(&face) + 0.1);
    assert_eq!(right(&slanted.with_palette(0)), right(&slanted));
    assert_eq!(right(&slanted.with_variations(&[])), right(&slanted));
    assert_eq!(right(&slanted.with_slant(0.5)), right(&slanted));
    for angle in [0.0, f32::NAN, f32::INFINITY] {
        assert_eq!(right(&slanted.with_slant(angle)), right(&face));
    }
    // Straight to the side would be infinitely wide.
    let extreme = |angle: f32| {
        face.with_slant(angle)
            .font()
            .outline(glyph)
            .unwrap()
            .bounds()
    };
    assert_eq!(extreme(1.6), extreme(100.0));
    assert!(extreme(1.6).width() < 5.0);
}
