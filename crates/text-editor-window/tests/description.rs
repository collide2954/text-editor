#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use std::ops::Range;

use session::Session;
use text_editor_protocol::{
    Answer, Call, Event, Fault, FileId, Form, Kind, Passage, Problem, Span, TerminalId,
};
use text_editor_window::{Effect, Tone};

const FILE: FileId = FileId(0);

fn description(text: &str) -> Answer {
    let passage = |line: &str| Passage { text: line.into(), ..Passage::default() };
    Answer::Description {
        title: "fn one() -> u8".into(),
        text: text.trim_end().lines().map(passage).collect(),
    }
}

fn bottom(session: &mut Session) -> String {
    session.editor.screen(20, 40).bottom
}

/// Lets the cursor rest, and says whether that made a call.
fn rest(session: &mut Session) -> bool {
    session.calls.clear();
    let Some(here) = session.editor.resting() else { return false };
    let effects = session.editor.describe(here);
    session.take(effects);
    !session.calls.is_empty()
}

fn reading(text: &str) -> Session {
    let mut session = Session::with("one();");
    session.editor.set_size(20, 40);
    session.press("C-h .");
    session.answer(Ok(description(text)));
    session
}

fn lines(session: &mut Session) -> Vec<String> {
    session.editor.screen(20, 40).documentation.unwrap().lines()
}

/// The row and the cell of each cursor in the pane.
fn cursors(session: &mut Session) -> Vec<(usize, usize)> {
    let rows = session.editor.screen(20, 40).documentation.unwrap().rows.into_iter().enumerate();
    rows.flat_map(|(at, row)| row.cursors.into_iter().map(move |cell| (at, cell))).collect()
}

#[test]
fn a_short_text_has_a_pane_of_its_own_height() {
    let heights = |session: &mut Session| {
        let screen = session.editor.screen(20, 40);
        (screen.rows.len(), screen.documentation.map(|pane| (pane.height, pane.lines().len())))
    };
    let mut session = Session::with(&"one();\n".repeat(40));
    session.editor.set_size(20, 40);
    session.press("C-h .");
    session.answer(Ok(description("It returns a number.")));
    // The mode line and the space around it take two rows.
    assert_eq!(heights(&mut session), (15, Some((3, 3))));
    // The text has another line in a narrow window, and a long text has the usual height.
    session.editor.set_size(20, 12);
    let screen = session.editor.screen(20, 12);
    assert_eq!((screen.rows.len(), screen.documentation.unwrap().height), (13, 5));
    session.press("q");
    assert_eq!(heights(&mut session), (20, None));
    session.press("C-h .");
    session.answer(Ok(description(&"It returns a number.\n".repeat(30))));
    assert_eq!(heights(&mut session), (10, Some((8, 8))));
}

#[test]
fn the_documentation_has_colors_that_wrap_with_it() {
    let passage = |text: &str, form, name: Option<Range<usize>>| Passage {
        text: text.into(),
        form,
        names: name.into_iter().collect(),
    };
    let text = vec![
        passage("Examples", Form::Heading, None),
        passage("It returns a number that `one` has.", Form::Text, Some(13..33)),
        passage("let a = one();", Form::Code, None),
        passage("let b = 2;", Form::Code, None),
    ];
    let mut session = Session::with("one();");
    session.editor.set_size(20, 24);
    session.press("C-h .");
    session.answer(Ok(Answer::Description { title: "fn one()".into(), text }));
    let code = vec!["fn one()".to_owned(), "let a = one();\nlet b = 2;".to_owned()];
    assert_eq!(session.calls.last().unwrap().call, Call::Color { path: "/a.rs".into(), code });
    let shown = |session: &mut Session| {
        let rows = session.editor.screen(20, 24).documentation.unwrap().rows;
        let colors = rows.iter().map(|row| {
            let parts = row.parts.iter().filter(|part| part.kind.is_some());
            let heads = row.pieces.iter().filter(|piece| piece.tone == Tone::Head);
            let heads = heads.map(|piece| (piece.cell, piece.text.clone()));
            heads.chain(parts.map(|part| (part.cell, part.text.clone()))).collect::<Vec<_>>()
        });
        colors.collect::<Vec<_>>()
    };
    let cell = |cell, text: &str| vec![(cell, text.to_owned())];
    let name = [cell(13, "number "), cell(0, "that `one` ha")];
    let mut expected = vec![Vec::new(), Vec::new(), cell(0, "Examples")];
    expected.extend(name.clone());
    expected.extend([Vec::new(), Vec::new()]);
    assert_eq!(shown(&mut session), expected);
    let word = |start, end, kind| vec![Span { start, end, kind }];
    let colors = vec![
        vec![word(3, 6, Kind::Function)],
        vec![word(0, 3, Kind::Keyword), word(8, 9, Kind::Constant)],
    ];
    session.answer(Ok(Answer::Colors(colors.clone())));
    (expected[0], expected[5], expected[6]) = (cell(3, "one"), cell(0, "let"), cell(8, "2"));
    assert_eq!(shown(&mut session), expected);

    // The highlights of older documentation are ignored.
    session.press("q C-h .");
    session.answer(Ok(description("")));
    let old = session.calls.last().unwrap().id;
    session.press("q C-h .");
    session.answer(Ok(Answer::Description { title: "one: u8".into(), text: Vec::new() }));
    session.reply(old, Ok(Answer::Colors(colors)));
    assert_eq!(shown(&mut session), [Vec::new()]);
}

#[test]
fn a_cursor_that_rests_on_a_name_shows_its_type_until_it_moves() {
    let mut session = Session::with("one();");
    assert!(rest(&mut session));
    assert_eq!(session.calls[0].call, Call::Describe { file: FILE, position: 0 });
    session.answer(Ok(description("")));
    assert_eq!(bottom(&mut session), "fn one() -> u8");
    session.press("right");
    assert_eq!(bottom(&mut session), "");
}

#[test]
fn a_cursor_that_moved_in_the_meantime_does_not_rest() {
    let mut session = Session::with("one();");
    let here = session.editor.resting().unwrap();
    session.press("right");
    assert_eq!(session.editor.describe(here), []);
    assert_ne!(session.editor.resting(), Some(here));
    assert!(rest(&mut session));
    let call = session.calls[0].id;
    session.press("right");
    session.reply(call, Ok(description("")));
    assert_eq!(bottom(&mut session), "");
}

#[test]
fn only_a_name_is_described_and_only_when_the_line_is_free() {
    let mut session = Session::with("one ( 12");
    session.press("end");
    assert!(!rest(&mut session));
    session.press("left left left");
    assert!(!rest(&mut session));
    session.press("home M-x");
    assert!(!rest(&mut session));
    session.press("ESC C-x");
    assert!(!rest(&mut session));
    session.press("q");
    assert!(!rest(&mut session));
    session.press("right");
    assert!(rest(&mut session));
    let fault = Fault { start: 0, end: 1, is_error: true, message: "bad".into() };
    session.editor.hear(Event::Faults { file: FILE, index: 0, edits: 0, faults: vec![fault] });
    assert!(!rest(&mut session));
}

#[test]
fn a_name_without_a_type_stays_quiet() {
    let mut session = Session::with("one();");
    rest(&mut session);
    session.answer(Err(Problem::NoServer));
    assert_eq!(bottom(&mut session), "");
}

#[test]
fn the_documentation_opens_below_the_file_and_q_closes_it() {
    let mut session = reading("Gives one.\n\n    let a = one();");
    let screen = session.editor.screen(20, 40);
    let pane = screen.documentation.unwrap();
    assert_eq!(pane.lines(), ["fn one() -> u8", "", "Gives one.", "", "    let a = one();"]);
    assert!(pane.mode.is_active && pane.height == 5);
    session.press("x");
    assert_eq!(session.text(), "one();");
    assert!(session.editor.message().starts_with("Press q to close"));
    session.press("q x");
    assert_eq!(session.editor.screen(20, 40).documentation, None);
    assert_eq!(session.text(), "xone();");
}

#[test]
fn the_documentation_scrolls_and_breaks_long_lines() {
    let mut session = reading(&"many words ".repeat(40));
    let first = lines(&mut session);
    assert_eq!(first[2].trim_end(), "many words many words many words many");
    session.press("next");
    assert_eq!((&lines(&mut session)[..2], cursors(&mut session)), (&first[6..], vec![(0, 0)]));
    session.press("prior");
    assert_eq!((lines(&mut session), cursors(&mut session)), (first.clone(), vec![(0, 0)]));
    session.press("M->");
    let last = lines(&mut session);
    session.press("next C-n");
    assert_eq!(lines(&mut session), last);
    session.editor.scroll_pane(-99);
    assert_eq!((lines(&mut session), cursors(&mut session)), (first, vec![]));
    session.editor.scroll_pane(99);
    assert_eq!(lines(&mut session), last);
}

#[test]
fn a_cursor_moves_in_the_documentation_as_in_a_file() {
    let mut session = reading("Gives one.\n\n    let a = one();");
    assert_eq!(cursors(&mut session), [(0, 0)]);
    let pane = session.editor.screen(20, 40).documentation.unwrap();
    assert_eq!(pane.mode.to_string(), "U:%%-  *help*  All  (1,1)  (Help)");
    for (keys, cursor) in [
        ("C-n C-n M-f", (2, 5)),
        ("C-e", (2, 10)),
        ("C-n C-n", (4, 10)),
        ("C-a", (4, 4)),
        ("C-a", (4, 0)),
        ("M-> C-b", (4, 17)),
        ("M-<", (0, 0)),
    ] {
        session.press(keys);
        assert_eq!(cursors(&mut session), [cursor], "{keys}");
    }
    session.press("C-S-down C-S-down");
    assert_eq!(cursors(&mut session), [(0, 0), (1, 0), (2, 0)]);
    session.press("ESC");
    assert_eq!(cursors(&mut session).len(), 1);
    assert_eq!(session.editor.document().selections().len(), 1);
    assert_eq!(session.editor.document().selections().primary().head, 0);
}

#[test]
fn a_selection_in_the_documentation_can_be_copied() {
    let mut session = reading("Gives one.\n\n\tlet a = one();");
    session.press("C-SPC C-e M-w");
    session.press("C-n C-a M-w S-down S-right M-w C-x h M-w");
    let all = "fn one() -> u8\n\nGives one.\n\n\tlet a = one();";
    let expected = ["fn one() -> u8", "\n", "\nG", all];
    assert_eq!(session.effects, expected.map(|text| Effect::Copy(text.into())));
    let rows = session.editor.screen(20, 40).documentation.unwrap().rows;
    let selected: Vec<_> = rows.into_iter().flat_map(|row| row.selected).collect();
    assert_eq!(selected, [0..15, 0..1, 0..11, 0..1, 0..18]);
    session.press("C-g");
    let rows = session.editor.screen(20, 40).documentation.unwrap().rows;
    assert!(rows.iter().all(|row| row.selected.is_empty()));
}

#[test]
fn a_mark_in_the_file_is_not_one_in_the_documentation() {
    let mut session = reading("Gives one.");
    session.press("C-x o C-SPC C-f C-x o C-f C-SPC C-x o C-f");
    let effects = session.editor.release();
    assert_eq!(effects, [Effect::OfferSelection("on".into())]);
    session.press("C-x o C-f M-w");
    assert_eq!(session.effects, [Effect::Copy("n".into())]);
}

#[test]
fn a_copy_has_no_line_break_that_the_pane_added() {
    let line = "many words ".repeat(20);
    let mut session = reading(&line);
    session.press("C-n C-n C-n C-n C-a M-w");
    session.press("C-SPC M-> M-w");
    let text = |session: &Session| match session.effects.last() {
        Some(Effect::Copy(text)) => text.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(session.effects[0], Effect::Copy(line.trim_end().into()));
    assert!(!text(&session).contains('\n') && line.contains(&text(&session)));
    assert!(text(&session).len() > 80);
    // Another width breaks the line elsewhere, and the selection stays on its text.
    session.editor.set_size(20, 33);
    assert_eq!(lines(&mut session).last().unwrap().trim_end(), "many words many words");
    session.press("M-w");
    assert_eq!(session.effects[1], session.effects[2]);
}

#[test]
fn a_long_word_and_a_wide_letter_break_inside_the_pane() {
    let mut session = reading(&format!("a {}\n\n{}", "b".repeat(50), "\u{65e5}".repeat(21)));
    let rows = lines(&mut session);
    assert_eq!(rows[2..5], ["a ", &"b".repeat(39), &"b".repeat(11)]);
    assert_eq!(rows[6..], ["\u{65e5}".repeat(19), "\u{65e5}".repeat(2)]);
    session.press("C-n C-n C-n C-e");
    assert_eq!(cursors(&mut session), [(3, 39)]);
}

#[test]
fn the_mouse_selects_in_the_documentation() {
    let mut session = reading("Gives one.");
    session.press("C-x o");
    session.take_click(2, 6);
    assert_eq!(cursors(&mut session), [(2, 6)]);
    assert!(session.editor.screen(20, 40).documentation.unwrap().mode.is_active);
    assert_eq!(session.editor.release(), []);
    session.editor.select_in_pane(2, 9);
    assert_eq!(session.editor.release(), [Effect::OfferSelection("one".into())]);
    session.editor.select_in_pane(0, 3);
    assert_eq!(session.editor.release(), [Effect::OfferSelection("one() -> u8\n\nGives ".into())]);
    // The mode line of the pane only takes the focus.
    session.press("C-x o");
    let effects = session.editor.click_pane(None);
    session.take(effects);
    session.press("M-w");
    assert_eq!(session.effects, [Effect::Copy("one() -> u8\n\nGives ".into())]);
    assert_eq!(session.text(), "one();");
}

/// A click ends a long message, and the document stays under the mouse.
#[test]
fn the_documentation_stays_in_its_place_after_a_click() {
    let text: Vec<_> = (1..=60).map(|line| format!("- line {line}")).collect();
    let mut session = reading(&text.join("\n"));
    session.press("M->");
    let first = lines(&mut session).remove(0);
    session.editor.report("Saved /work/with/a/very/long/path/to/the/file.rs".into());
    let moved = lines(&mut session);
    assert_ne!(moved[0], first);
    session.take_click(1, 2);
    assert_eq!(lines(&mut session)[..moved.len()], moved);
    session.editor.select_in_pane(1, 2);
    session.editor.release();
    assert_eq!(cursors(&mut session), [(1, 2)]);
    session.press("M-<");
    assert_eq!(lines(&mut session)[0], "fn one() -> u8");
    session.press("M->");
    assert_eq!(lines(&mut session)[0], first);
}

#[test]
fn a_prompt_keeps_the_mouse_out_of_the_documentation() {
    let mut session = reading("Gives one.");
    session.press("M-x");
    session.take_click(2, 6);
    session.editor.select_in_pane(2, 9);
    assert_eq!(session.editor.release(), []);
    session.press("ESC");
    assert_eq!(cursors(&mut session), [(0, 0)]);
}

#[test]
fn the_user_can_go_between_the_file_and_the_documentation() {
    let mut session = reading("Gives one.");
    session.press("C-x o q");
    assert_eq!(session.text(), "qone();");
    session.press("C-x o q");
    assert_eq!(session.text(), "qone();");
    assert_eq!(session.editor.screen(20, 40).documentation, None);
}

#[test]
fn a_command_that_changes_the_text_waits_for_the_file() {
    let mut session = reading("Gives one.");
    session.press("M-x c u t RET C-y");
    let effects = session.editor.paste("text");
    session.take(effects);
    assert_eq!((session.text().as_str(), session.effects.len()), ("one();", 0));
}

#[test]
fn the_pane_shows_the_terminal_or_the_documentation() {
    let mut session = Session::with("one();");
    session.editor.set_size(20, 40);
    session.press("C-x t");
    session.answer(Ok(Answer::Terminal { terminal: TerminalId(0) }));
    session.press("C-x o C-h .");
    session.answer(Ok(description("Gives one.")));
    let screen = session.editor.screen(20, 40);
    assert!(screen.terminal.is_none() && screen.documentation.is_some());
    session.press("q");
    let screen = session.editor.screen(20, 40);
    assert!(!screen.terminal.unwrap().is_active && screen.documentation.is_none());
    session.press("C-h .");
    session.answer(Ok(description("Gives one.")));
    session.press("C-x t l");
    assert!(matches!(session.calls.last().unwrap().call, Call::Type { .. }));
    assert!(session.editor.screen(20, 40).terminal.unwrap().is_active);
}

#[test]
fn a_name_without_documentation_gets_a_plain_message() {
    let mut session = Session::with("one();");
    session.press("C-h .");
    session.answer(Ok(Answer::Description { title: String::new(), text: Vec::new() }));
    assert_eq!(session.editor.message(), "No documentation found");
    session.press("C-h .");
    session.answer(Err(Problem::NoServer));
    assert_eq!(session.editor.message(), "No language server is ready for this file");
}

#[test]
fn a_click_on_a_name_after_a_message_lets_the_cursor_rest() {
    let mut session = Session::with("one();");
    session.editor.screen(20, 40);
    session.press("C-x q");
    assert!(!rest(&mut session));
    session.editor.click(0, 1, false);
    assert!(rest(&mut session));
}
