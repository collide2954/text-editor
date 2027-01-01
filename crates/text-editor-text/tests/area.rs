#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use text_editor_text::{Area, Change, Document, Object, Piece, Selection, Selections, Shape, Text};

/// Returns the text without its `|`, and the positions of these marks.
fn marked(text: &str) -> (Text, Vec<usize>) {
    let mut plain = String::new();
    let mut marks = Vec::new();
    for character in text.chars() {
        match character {
            '|' => marks.push(plain.chars().count()),
            own => plain.push(own),
        }
    }
    (Text::from(plain.as_str()), marks)
}

fn mark(text: &Text, marks: &[usize]) -> String {
    let mut parts = String::new();
    let mut from = 0;
    for at in marks {
        parts.push_str(&text.slice(from..*at));
        parts.push('|');
        from = *at;
    }
    parts + &text.slice(from..text.len())
}

/// Returns the text with the ends of the object at the first `|`.
fn object(text: &str, name: &str, times: usize, is_around: bool) -> Option<String> {
    let (text, at) = marked(text);
    let area = name.parse::<Object>().unwrap().at(&text, at[0], times, is_around)?;
    let range = area.range(&text);
    Some(mark(&text, &[range.start, range.end]))
}

#[test]
fn an_object_has_an_inside_and_an_outside() {
    for (before, name, times, inside, around) in [
        ("a.b|c d", "word", 1, Some("a.|bc| d"), Some("a.|bc |d")),
        ("a b|c", "word", 1, Some("a |bc|"), Some("a| bc|")),
        ("a |  b", "word", 1, Some("a|   |b"), Some("a|   b|")),
        ("|a b c", "word", 2, Some("|a |b c"), Some("|a b |c")),
        ("a.b|c d", "long-word", 1, Some("|a.bc| d"), Some("|a.bc |d")),
        ("a\nb|\n\nc", "paragraph", 1, Some("|a\nb|\n\nc"), Some("|a\nb\n|\nc")),
        ("a = \"b |c\";", "\"", 1, Some("a = \"|b c|\";"), Some("a =| \"b c\"|;")),
        ("a = |'b\\'c' d", "'", 1, Some("a = '|b\\'c|' d"), Some("a = |'b\\'c' |d")),
        ("a |b", "\"", 1, None, None),
        ("f(a, (b|))", "(", 1, Some("f(a, (|b|))"), Some("f(a, |(b)|)")),
        ("f(a, (b|))", "(", 2, Some("f(|a, (b)|)"), Some("f|(a, (b))|")),
        ("f(a, (b|))", "(", 3, None, None),
        ("f |= a[1]", "[", 1, Some("f = a[|1|]"), Some("f = a|[1]|")),
        ("{\n  a|;\n}", "{", 1, Some("{\n|  a;|\n}"), Some("|{\n  a;\n}|")),
        ("<p>a <b>|c</b></p>", "tag", 1, Some("<p>a <b>|c|</b></p>"), None),
        ("<p>a <b>|c</b></p>", "tag", 2, Some("<p>|a <b>c</b>|</p>"), None),
        ("<p>a <br/>|</p>", "tag", 1, Some("<p>|a <br/>|</p>"), Some("|<p>a <br/></p>|")),
        ("<p>|a", "tag", 1, None, None),
    ] {
        assert_eq!(object(before, name, times, false).as_deref(), inside, "{before:?} {name}");
        if around.is_some() || inside.is_none() {
            assert_eq!(object(before, name, times, true).as_deref(), around, "{before:?} {name}");
        }
    }
}

/// Returns the text with the selection after another object, which starts between two marks.
fn beyond(text: &str, name: &str, is_backward: bool, is_around: bool) -> Option<String> {
    let (text, ends) = marked(text);
    let object: Object = name.parse().unwrap();
    let area = object.beyond(&text, &(ends[0]..ends[1]), is_backward, (1, is_around))?;
    let range = area.range(&text);
    Some(mark(&text, &[range.start, range.end]))
}

#[test]
fn a_selection_grows_by_an_object() {
    for (before, name, is_backward, is_around, after) in [
        ("|a| b c", "word", false, false, Some("|a |b c")),
        ("|a |b c", "word", false, true, Some("|a b |c")),
        ("a |b| c", "word", true, false, Some("a| b| c")),
        ("(a (|b|))", "(", false, false, Some("(|a (b)|)")),
        ("(a |(b)|)", "(", false, true, Some("|(a (b))|")),
        ("|(a)|", "(", false, true, None),
        ("<p><b>|a|</b></p>", "tag", false, true, Some("<p>|<b>a</b>|</p>")),
    ] {
        let grown = beyond(before, name, is_backward, is_around);
        assert_eq!(grown.as_deref(), after, "{before:?} {name}");
    }
}

/// Returns the text after a change of areas, with a mark at each cursor.
fn changed(text: &Text, change: impl FnOnce(&mut Document) -> Change) -> String {
    let mut document = Document::new(text.clone());
    let done = change(&mut document);
    let cursors: Vec<_> = document.selections().iter().map(|selection| selection.head).collect();
    let after = mark(document.text(), &cursors);
    let mut again = text.clone();
    done.apply(&mut again).unwrap();
    assert_eq!(&again, document.text());
    document.undo();
    assert_eq!(document.text(), text);
    after
}

#[test]
fn whole_lines_are_deleted_with_a_line_break() {
    for (text, lines, after) in [
        ("a\n b\nc", 0..=0, " |b\nc"),
        ("a\nb\n c", 1..=1, "a\n |c"),
        ("a\nb", 1..=1, "|a"),
        ("a\nb\n", 1..=1, "|a\n"),
        ("a\nb", 0..=1, "|"),
    ] {
        let area = Area::Lines(lines.clone());
        let text = Text::from(text);
        assert_eq!(changed(&text, |own| own.delete_areas(&[area])), after, "{text} {lines:?}");
    }
}

#[test]
fn a_block_has_the_same_columns_in_each_line() {
    let (text, ends) = marked("a|bcd\ne\nfg|hi");
    let area = Area::block(&text, ends[0], ends[1], false);
    let piece = Piece::of(&text, std::slice::from_ref(&area));
    assert_eq!(piece, Piece { text: "bc\n\ngh".into(), shape: Shape::Block });
    assert_eq!(changed(&text, |own| own.delete_areas(std::slice::from_ref(&area))), "a|d\ne\nfi");
    let to_ends = Area::block(&text, ends[0], ends[1], true);
    assert_eq!(Piece::of(&text, &[to_ends]).text, "bcd\n\nghi");
    let upper = |own: &str| own.to_uppercase();
    assert_eq!(changed(&text, |own| own.map_areas(&[area], upper)), "a|BCd\ne\nfGHi");
}

/// A woman with a laptop, a hand with a skin color, and a letter with an accent of its own.
#[test]
fn an_emoji_of_several_characters_is_one_column_of_a_block() {
    let (text, ends) = marked("|\u{1f469}\u{200d}\u{1f4bb}ab\nplain\n\u{1f44d}\u{1f3fd}|e\u{301}d");
    let area = Area::block(&text, ends[0], ends[1], false);
    let deleted = changed(&text, |own| own.delete_areas(std::slice::from_ref(&area)));
    assert_eq!(deleted, "|b\nain\nd");
    let replaced = changed(&text, |own| own.map_areas(&[area], |_| "z".into()));
    assert_eq!(replaced, "|zzb\nzzain\nzzd");
    // The piece goes to the same column in each line, and its rows have the same width.
    let piece = Piece { text: "\u{1f44d}\u{1f3fd}\nxy".into(), shape: Shape::Block };
    let put = changed(&text, |own| {
        own.select(&Selections::new(vec![Selection::cursor(0)]));
        own.put(&piece, true, 1)
    });
    let after =
        "\u{1f469}\u{200d}\u{1f4bb}|\u{1f44d}\u{1f3fd} ab\npxylain\n\u{1f44d}\u{1f3fd}e\u{301}d";
    assert_eq!(put, after);
    // The cursor is on the last emoji, and not inside it.
    let piece = Piece::new("\u{1f44d}\u{1f3fd}".into());
    let put = changed(&Text::from("ab"), |own| own.put(&piece, true, 1));
    assert_eq!(put, "a|\u{1f44d}\u{1f3fd}b");
}

#[test]
fn a_piece_goes_beside_the_cursor() {
    let characters = Piece { text: "xy".into(), shape: Shape::Characters };
    let lines = Piece { text: " x\n".into(), shape: Shape::Lines };
    let block = Piece { text: "xy\nz".into(), shape: Shape::Block };
    for (before, piece, is_after, times, after) in [
        ("a|bc", &characters, true, 1, "abx|yc"),
        ("a|bc", &characters, false, 2, "axyx|ybc"),
        ("|", &characters, true, 1, "x|y"),
        ("a|b\nc", &lines, true, 1, "ab\n |x\nc"),
        ("a|b\nc", &lines, false, 2, " |x\n x\nab\nc"),
        ("a\nb|", &lines, true, 1, "a\nb\n |x"),
        ("a|bc\nd\n", &block, true, 1, "ab|xyc\nd z\n"),
        ("a|bc\ndef", &block, false, 2, "a|xyxybc\ndz z ef"),
        ("ab|c", &block, false, 1, "ab|xyc\n  z"),
        // The line break at the end stays at the end.
        ("ab|c\n", &block, false, 1, "ab|xyc\n  z\n"),
        ("ab\n|", &block, false, 2, "ab\n|xyxy\nz z"),
    ] {
        let (text, at) = marked(before);
        let put = changed(&text, |own| {
            own.select(&Selections::new(vec![Selection::cursor(at[0])]));
            own.put(piece, is_after, times)
        });
        assert_eq!(put, after, "{before:?} {piece:?} {is_after} {times}");
    }
}

/// The size is known before the text is built, because a large count could need too much memory.
#[test]
fn the_size_of_a_repeated_piece_is_enough() {
    for (text, piece, shape) in [
        ("on|e", "ab", Shape::Characters),
        ("on|e", "a\nb\n", Shape::Lines),
        ("on|e", "a\nbc", Shape::Block),
        ("on|e\ntwo\nx", "a\n\nbcd\n", Shape::Block),
        ("|", "ä\nb", Shape::Block),
    ] {
        let (text, at) = marked(text);
        for (times, is_after) in [(1, true), (3, true), (3, false)] {
            let piece = Piece { text: piece.into(), shape };
            let mut document = Document::new(text.clone());
            document.select(&Selections::new(vec![Selection::cursor(at[0])]));
            document.put(&piece, is_after, times);
            let added = document.text().to_string().len() - text.to_string().len();
            let size = piece.size(times, text.place(at[0]).column);
            assert!(added <= size && size <= 4 * added + 4, "{piece:?}: {added} and {size}");
        }
    }
    let piece = Piece { text: "a\nb".into(), shape: Shape::Block };
    assert_eq!(piece.size(usize::MAX, 0), usize::MAX);
}

#[test]
fn a_piece_takes_the_place_of_an_area() {
    let characters = Piece { text: "xy".into(), shape: Shape::Characters };
    let lines = Piece { text: "x\n".into(), shape: Shape::Lines };
    let text = Text::from("abc\ndef\nghi");
    for (area, piece, after) in [
        (Area::Characters(1..2), &characters, "ax|yc\ndef\nghi"),
        (Area::Characters(1..2), &lines, "a\n|x\nc\ndef\nghi"),
        (Area::Lines(1..=1), &characters, "abc\n|xy\nghi"),
        (Area::Lines(1..=2), &lines, "abc\n|x"),
        (Area::block(&text, 1, 5, false), &characters, "ax|yc\ndxyf\nghi"),
        (Area::block(&text, 1, 5, false), &lines, "ac\ndf\n|x\nghi"),
    ] {
        let put =
            changed(&text, |own| own.replace_areas(std::slice::from_ref(&area), piece, true, 1));
        assert_eq!(put, after, "{area:?} {piece:?}");
    }
}

#[test]
fn joined_lines_have_one_space_between_them() {
    for (text, lines, keeps_space, after) in [
        ("a\n  b\nc", 0..=1, false, "a| b\nc"),
        ("a\n  b\nc", 0..=9, false, "a b| c"),
        ("a\n  b", 0..=1, true, "a|  b"),
        ("f(a\n)", 0..=1, false, "f(a|)"),
        ("a \nb", 0..=1, false, "a |b"),
        ("a\n\nb", 0..=2, false, "a| b"),
    ] {
        let joined = changed(&Text::from(text), |own| own.join_lines(&lines, keeps_space));
        assert_eq!(joined, after, "{text:?} {lines:?}");
    }
}

#[test]
fn a_piece_that_is_added_to_lines_becomes_a_line() {
    let piece = |text: &str, shape| Piece { text: text.into(), shape };
    for (one, other, text, shape) in [
        (piece("a", Shape::Characters), piece("b", Shape::Characters), "ab", Shape::Characters),
        (piece("a\n", Shape::Lines), piece("b", Shape::Characters), "a\nb\n", Shape::Lines),
        (piece("a", Shape::Characters), piece("b\n", Shape::Lines), "a\nb\n", Shape::Lines),
        (piece("a\nb", Shape::Block), piece("c", Shape::Characters), "a\nb\nc", Shape::Block),
    ] {
        let mut both = one.clone();
        both.add(&other);
        assert_eq!(both, piece(text, shape), "{one:?} {other:?}");
    }
    assert_eq!(Piece::new("a\n".into()).shape, Shape::Lines);
    assert_eq!(Piece::new("a\nb".into()).shape, Shape::Characters);
}

/// The visible cursor of a selection by whole characters is on its last one.
#[test]
fn a_visible_cursor_can_be_before_the_end_of_its_selection() {
    let mut document = Document::new(Text::from("abc"));
    let selection = Selections::new(vec![Selection { anchor: 0, head: 2 }]);
    document.select(&selection.with_cursors(vec![1]));
    assert_eq!(document.selections().cursor(), 1);
    assert_eq!(document.selections().cursors().collect::<Vec<_>>(), [1]);
    document.insert("x");
    assert_eq!(document.selections().cursor(), 1);
    assert_eq!(document.text().to_string(), "xc");
}

/// An undo step that is held open takes all changes until its end.
#[test]
fn a_held_step_takes_several_changes() {
    let mut document = Document::new(Text::from("a\nb"));
    document.hold_step(true);
    document.delete_areas(&[Area::Lines(0..=0)]);
    document.select(&Selections::new(vec![Selection::cursor(1)]));
    document.insert("c");
    document.hold_step(false);
    document.insert("d");
    assert_eq!(document.text().to_string(), "bcd");
    document.undo();
    assert_eq!(document.text().to_string(), "bc");
    document.undo();
    assert_eq!(document.text().to_string(), "a\nb");
}
