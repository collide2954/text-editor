#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, Event, FileId, Kind, Language, Span};
use text_editor_text::{Tags, Text};

const FILE: FileId = FileId(0);

/// A file in a language, with a unit from its plugin.
fn code(text: &str, indent: Option<&str>) -> Session {
    let mut session = Session::with(text);
    let indent = indent.map(Into::into);
    let language = Language { name: "A".into(), indent, ..Language::default() };
    session.editor.hear(Event::Language { file: FILE, language: Some(language) });
    session
}

/// Colors a part of each named line.
fn paint(session: &mut Session, lines: usize, parts: &[(usize, u32, u32, Kind)]) {
    let mut spans = vec![Vec::new(); lines];
    for &(line, start, end, kind) in parts {
        spans[line].push(Span { start, end, kind });
    }
    let edits = session.calls.iter().filter(|request| matches!(request.call, Call::Edit { .. }));
    let edits = u64::try_from(edits.count()).unwrap();
    let removed = lines;
    session.editor.hear(Event::Colors { file: FILE, edits, first: 0, removed, lines: spans });
}

fn head(session: &Session) -> usize {
    session.editor.document().selections().primary().head
}

#[test]
fn a_block_is_indented_while_it_is_typed() {
    let mut session = code("", None);
    session.press("a SPC { RET b ( RET c RET ) RET } RET d");
    assert_eq!(session.text(), "a {\n    b(\n        c\n    )\n}\nd");
    let mut copy = Text::from("");
    for request in &session.calls {
        if let Call::Edit { change, .. } = &request.call {
            change.apply(&mut copy).unwrap();
        }
    }
    assert_eq!(copy.to_string(), session.text());
}

#[test]
fn a_line_break_on_an_empty_line_stays_in_its_block() {
    let text = "a {\n    b\n\n    c\n}";
    let mut session = code(text, None);
    session.press("down down RET d");
    assert_eq!(session.text(), "a {\n    b\n\n    d\n    c\n}");
    let mut session = Session::with(text);
    session.press("down down RET d");
    assert_eq!(session.text(), "a {\n    b\n\nd\n    c\n}");
}

#[test]
fn the_unit_comes_from_the_file_or_else_from_the_plugin() {
    for (text, plugin, expected) in [
        ("a {", None, "a {\n    "),
        ("a {", Some("\t"), "a {\n\t"),
        ("a {\n  b\n}\nc {", Some("\t"), "a {\n  b\n}\nc {\n  "),
        ("a {\n\tb\n}\nc {", None, "a {\n\tb\n}\nc {\n\t"),
    ] {
        let mut session = code(text, plugin);
        session.press("M-> RET");
        assert_eq!(session.text(), expected);
    }
}

#[test]
fn a_line_break_between_brackets_is_one_step_of_undo() {
    let mut session = code("a {}", None);
    session.press("end left RET");
    assert_eq!((session.text().as_str(), head(&session)), ("a {\n    \n}", 8));
    session.press("b C-z");
    assert_eq!((session.text().as_str(), head(&session)), ("a {\n    \n}", 8));
    session.press("C-z");
    assert_eq!((session.text().as_str(), head(&session)), ("a {}", 3));
}

#[test]
fn brackets_in_comments_and_texts_are_ignored() {
    let text = "  a {\n  \"{\" // {\n    ";
    let mut session = code(text, None);
    paint(&mut session, 3, &[(1, 2, 5, Kind::Text), (1, 6, 10, Kind::Comment)]);
    session.press("M-> }");
    assert_eq!(session.text(), "  a {\n  \"{\" // {\n  }");
    session.press("C-z up end RET");
    assert_eq!(session.text(), "  a {\n  \"{\" // {\n  \n    ");
}

/// The host sends the colors of an older version while the user types.
#[test]
fn a_bracket_at_the_end_of_a_comment_is_ignored_before_its_colors_arrive() {
    let mut session = code("", None);
    session.press("/ /");
    paint(&mut session, 1, &[(0, 0, 2, Kind::Comment)]);
    session.press("SPC a SPC { RET b");
    assert_eq!(session.text(), "// a {\nb");

    let mut session = code("", None);
    session.press("/ /");
    let old = session.calls.clone();
    session.press("SPC a SPC {");
    let new = std::mem::replace(&mut session.calls, old);
    paint(&mut session, 1, &[(0, 0, 2, Kind::Comment)]);
    session.calls = new;
    session.press("RET b");
    assert_eq!(session.text(), "// a {\nb");

    // The code after a comment with an end does not belong to it.
    let mut session = code("/* a */", None);
    paint(&mut session, 1, &[(0, 0, 7, Kind::Comment)]);
    session.press("end SPC { RET b");
    assert_eq!(session.text(), "/* a */ {\n    b");
}

#[test]
fn a_closing_bracket_in_a_text_of_several_lines_stays() {
    let mut session = code("  a \"{\n", None);
    paint(&mut session, 2, &[(0, 4, 6, Kind::Text)]);
    session.press("M-> }");
    assert_eq!(session.text(), "  a \"{\n}");
}

#[test]
fn the_last_line_of_a_text_ends_it() {
    for last in ["world\"", "\"", "br\""] {
        let text = format!("  a(\"hello\n\n{last}\n");
        let mut session = code(&text, None);
        let end = u32::try_from(last.len()).unwrap();
        paint(&mut session, 4, &[(0, 4, 10, Kind::Text), (2, 0, end, Kind::Text)]);
        session.press("M-> )");
        assert_eq!(session.text(), format!("{text}  )"));
    }
}

#[test]
fn a_raw_text_goes_on_after_its_first_quote() {
    for start in ["\"", "r\"", "br##\""] {
        let text = format!("  a({start}\n");
        let mut session = code(&text, None);
        let end = u32::try_from(4 + start.len()).unwrap();
        paint(&mut session, 2, &[(0, 4, end, Kind::Text)]);
        session.press("M-> )");
        assert_eq!(session.text(), format!("{text})"));
    }
}

#[test]
fn a_tab_indents_code_and_shift_with_a_tab_goes_back() {
    let mut session = code("a {\nb", None);
    session.press("M-> TAB TAB");
    assert_eq!((session.text().as_str(), head(&session)), ("a {\n    b", 9));
    session.press("S-TAB");
    assert_eq!((session.text().as_str(), head(&session)), ("a {\nb", 5));
    session.press("C-x h TAB");
    assert_eq!(session.text(), "a {\n    b");
    assert_eq!(session.editor.document().selections().primary().range(), 0..9);
    session.press("S-TAB");
    assert_eq!(session.text(), "a {\nb");
}

#[test]
fn a_tab_keeps_the_blocks_of_a_language_without_brackets_around_them() {
    let mut session = Session::with("");
    let language = Language { name: "A".into(), block: Some(':'), ..Language::default() };
    session.editor.hear(Event::Language { file: FILE, language: Some(language) });
    session.press("a : RET b : RET c RET S-TAB d");
    assert_eq!(session.text(), "a:\n    b:\n        c\n    d");
    session.press("C-x h TAB");
    assert_eq!(session.text(), "    a:\n        b:\n            c\n        d");
    session.press("S-TAB");
    assert_eq!(session.text(), "a:\n    b:\n        c\n    d");
}

#[test]
fn a_new_line_follows_the_names_and_the_items_of_a_list() {
    let mut session = Session::with("");
    let (indent, block_text) = (Some("  ".into()), vec!["|".into()]);
    let (block, item) = (Some(':'), Some('-'));
    let language = Language { indent, block, block_text, item, ..Language::default() };
    session.editor.hear(Event::Language { file: FILE, language: Some(language) });
    for (line, back) in [("steps:", 0), ("- run: |", 0), ("echo", 1), ("with:", 0), ("a: 1", 2)] {
        session.write(line);
        session.press("RET");
        for _ in 0..back {
            session.press("S-TAB");
        }
    }
    session.write("- b");
    let expected = "steps:\n  - run: |\n      echo\n    with:\n      a: 1\n  - b";
    assert_eq!(session.text(), expected);
}

#[test]
fn a_tab_in_a_file_without_a_language_inserts_one_unit() {
    let mut session = Session::with("a {\nb");
    session.press("M-> TAB");
    assert_eq!(session.text(), "a {\nb    ");
    session.press("C-z C-x h TAB");
    assert_eq!(session.text(), "    a {\n    b");
    session.press("S-TAB");
    assert_eq!(session.text(), "a {\nb");
}

#[test]
fn a_paste_is_not_indented() {
    let mut session = code("a {\n    ", None);
    session.press("M->");
    let effects = session.editor.paste("b\n}");
    session.take(effects);
    assert_eq!(session.text(), "a {\n    b\n}");
}

#[test]
fn a_bracket_in_a_prompt_is_only_a_letter() {
    let mut session = code("a", None);
    session.press("C-x C-f / } TAB RET");
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path: "/}".into() });
    session.answer(Ok(Answer::Done));
    assert_eq!(session.text(), "a");
}

#[test]
fn a_tag_is_indented_only_in_a_language_with_tags() {
    for (tags, expected) in [
        (Some(Tags::Html), "<a>\n    b\n</a>\n"),
        (Some(Tags::Jsx), "<a>\n    b\n</a>\n"),
        (None, "<a>\nb\n</a>\n"),
    ] {
        let mut session = Session::with("");
        let language = Language { tags, ..Language::default() };
        session.editor.hear(Event::Language { file: FILE, language: Some(language) });
        session.press("< a > RET b RET < / a > RET");
        assert_eq!(session.text(), expected, "{tags:?}");
    }
}
