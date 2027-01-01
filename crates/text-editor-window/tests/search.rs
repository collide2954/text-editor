//! The incremental search and `go-to-line`.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use session::listing::{file, here, items, line, lines, listed, listing};
use text_editor_protocol::{Answer, Call, Event, FileId, Passage, Step, TerminalId};
use text_editor_text::{Change, Edit};
use text_editor_window::{Command, Effect, Found, Moves, Screen};

/// A file in a window with 12 rows.
fn session(text: &str) -> Session {
    let mut session = Session::with(text);
    session.editor.set_size(12, 40);
    screen(&mut session);
    session
}

/// A file with 100 lines, where each tenth line has the word `ten`.
fn long() -> Session {
    let line = |line| if line % 10 == 0 { format!("ten {line}\n") } else { "line\n".into() };
    session(&(1..=100).map(line).collect::<String>())
}

fn screen(session: &mut Session) -> Screen {
    session.editor.screen(12, 40)
}

/// The label and the input of the prompt, and the text at the right end of the minibuffer.
fn bottom(session: &mut Session) -> (String, String) {
    let Screen { bottom, note, .. } = screen(session);
    (bottom, note)
}

fn note(session: &mut Session) -> String {
    screen(session).note
}

/// The anchor and the head of each selection.
fn selections(session: &Session) -> Vec<(usize, usize)> {
    let selections = session.editor.document().selections().iter();
    selections.map(|selection| (selection.anchor, selection.head)).collect()
}

fn head(session: &Session) -> usize {
    session.editor.document().selections().primary().head
}

fn first_line(session: &mut Session) -> usize {
    screen(session).rows[0].line
}

/// The matches of each row, as their first and last cells, with the current match last.
fn found(session: &mut Session) -> Vec<Vec<(usize, usize, bool)>> {
    let cells = |found: Found| (found.cells.start, found.cells.end, found.is_current);
    let rows = screen(session).rows.into_iter();
    rows.map(|row| row.found.into_iter().map(cells).collect()).collect()
}

#[test]
fn a_search_jumps_while_typing_and_counts() {
    let mut session = session("one two\nOne tone");
    session.press("C-s o");
    assert_eq!(bottom(&mut session), ("Search: o".into(), "1 of 4".into()));
    assert_eq!(head(&session), 1);
    session.press("n e");
    assert_eq!((head(&session), note(&mut session).as_str()), (3, "1 of 3"));
    for (key, end, count) in [("C-s", 11, "2 of 3"), ("C-s", 16, "3 of 3"), ("C-s", 3, "1 of 3")] {
        session.press(key);
        assert_eq!((head(&session), note(&mut session).as_str()), (end, count));
    }
    assert_eq!(screen(&mut session).bottom_cursor, Some(11));
}

#[test]
fn a_search_backward_stops_at_the_starts() {
    let mut session = session("one two\nOne tone");
    session.press("C-e C-r o");
    assert_eq!(bottom(&mut session), ("Search backward: o".into(), "2 of 4".into()));
    session.press("n e");
    assert_eq!((head(&session), note(&mut session).as_str()), (0, "1 of 3"));
    session.press("C-r");
    assert_eq!((head(&session), note(&mut session).as_str()), (13, "3 of 3"));
    session.press("C-r");
    assert_eq!(head(&session), 8);
    session.press("C-s");
    let expected = ("Search: one".into(), "3 of 3".into());
    assert_eq!((head(&session), bottom(&mut session)), (16, expected));
}

#[test]
fn a_search_begins_at_the_cursor_and_goes_around() {
    let mut session = session("one two\nOne tone");
    session.press("C-e C-s o n e");
    assert_eq!(head(&session), 11);
    session.press("C-g C-s t w");
    assert_eq!((head(&session), note(&mut session).as_str()), (6, "1 of 1"));
}

#[test]
fn without_a_match_the_cursor_waits_at_the_start() {
    let mut session = session("one two three");
    session.press("C-f C-s t w o o");
    assert_eq!((head(&session), note(&mut session).as_str()), (1, "No match"));
    assert_eq!(found(&mut session), [[]]);
    session.press("DEL");
    assert_eq!((head(&session), note(&mut session).as_str()), (7, "1 of 1"));
    session.press("DEL DEL DEL");
    assert_eq!(bottom(&mut session), ("Search: ".into(), String::new()));
    assert_eq!(head(&session), 1);
    session.press("DEL");
    assert!(session.editor.prompt().is_some());
}

#[test]
fn an_uppercase_letter_in_the_input_counts() {
    let mut session = session("one One");
    session.press("C-s O n e");
    assert_eq!((head(&session), note(&mut session).as_str()), (7, "1 of 1"));
}

#[test]
fn enter_ends_a_search_and_the_way_back_goes_to_its_start() {
    let mut session = session("one two three");
    session.press("C-f C-s t h RET");
    assert_eq!((head(&session), session.editor.prompt()), (10, None));
    assert_eq!(bottom(&mut session), (String::new(), String::new()));
    assert_eq!(found(&mut session), [[]]);
    session.press("M-,");
    assert_eq!(head(&session), 1);
    session.press("C-s RET M-,");
    assert_eq!(session.editor.message(), "No earlier position to go back to");
}

#[test]
fn a_key_of_another_command_ends_the_search_and_runs() {
    for (key, end) in [("C-e", 13), ("home", 0), ("right", 8), ("C-d", 7), ("M-f", 13)] {
        let mut session = session("one two three");
        session.press("C-s t w o");
        session.press(key);
        assert_eq!((head(&session), session.editor.prompt()), (end, None), "{key}");
    }
    let mut session = session("one two three");
    session.press("C-s t w o C-x");
    assert_eq!((session.editor.prompt(), session.editor.pending().as_str()), (None, "C-x"));
    session.press("d");
    assert_eq!(session.editor.prompt().unwrap().label, "Dired: ");
    session.press("C-g M-,");
    assert_eq!(head(&session), 0);
}

#[test]
fn a_canceled_search_returns_to_its_start() {
    for key in ["C-g", "ESC"] {
        let mut session = long();
        session.press("C-n C-S-down C-SPC C-f");
        let before = selections(&session);
        assert_eq!(before, [(5, 6), (10, 11)]);
        session.press("C-s t e n SPC 7 0");
        assert!(first_line(&mut session) > 60);
        session.press(key);
        assert_eq!((selections(&session), first_line(&mut session)), (before, 1), "{key}");
        session.press("C-f");
        assert_eq!(selections(&session), [(5, 7), (10, 12)]);
    }
}

#[test]
fn a_search_scrolls_only_to_a_match_out_of_sight() {
    let mut session = long();
    session.press("C-s t e n");
    assert_eq!(first_line(&mut session), 1);
    session.press("C-s");
    // A third of the rows is above the match.
    assert_eq!(first_line(&mut session), 16);
    session.press("SPC 1 0 x");
    assert_eq!((note(&mut session).as_str(), first_line(&mut session)), ("No match", 16));
    session.press("C-g");
    assert_eq!(first_line(&mut session), 1);
    session.press("C-s t e n SPC 9 0");
    assert_eq!(first_line(&mut session), 86);
    session.press("DEL DEL");
    assert_eq!(first_line(&mut session), 1);
}

#[test]
fn a_search_after_the_wheel_begins_where_the_cursor_is() {
    let mut session = long();
    session.editor.scroll(50);
    session.press("C-s t e n");
    assert_eq!(first_line(&mut session), 1);
    session.editor.scroll(50);
    assert_eq!(first_line(&mut session), 51);
    session.press("C-g");
    assert_eq!(first_line(&mut session), 1);
}

#[test]
fn a_longer_input_goes_on_from_the_last_match() {
    let mut session = session("to tea, to ten, to tea");
    session.press("C-s t e C-s C-s a");
    assert_eq!((head(&session), note(&mut session).as_str()), (22, "2 of 2"));
    session.press("x");
    assert_eq!((head(&session), note(&mut session).as_str()), (21, "No match"));
    session.press("DEL DEL");
    assert_eq!((head(&session), note(&mut session).as_str()), (21, "3 of 3"));
}

#[test]
fn a_search_extends_the_selection_of_the_mark() {
    let mut session = session("one two three");
    session.press("C-f C-SPC C-s t w o");
    assert_eq!(selections(&session), [(1, 7)]);
    session.press("t");
    assert_eq!(selections(&session), [(1, 1)]);
    session.press("DEL RET C-f");
    assert_eq!(selections(&session), [(1, 8)]);
    session.press("C-g S-right C-s t h r");
    assert_eq!(selections(&session), [(11, 11)]);
}

#[test]
fn an_empty_input_repeats_the_last_search() {
    let mut session = session("one two one");
    session.press("C-s C-s");
    assert_eq!(note(&mut session), "No earlier search");
    session.press("o n e");
    assert_eq!(note(&mut session), "1 of 2");
    session.press("RET C-s C-s");
    let expected = ("Search: one".into(), "2 of 2".into());
    assert_eq!((head(&session), bottom(&mut session)), (11, expected));
    session.press("C-g M-< C-s M-r o . e C-g C-e C-r C-r");
    let expected = ("Regex search backward: o.e".into(), "2 of 2".into());
    assert_eq!((head(&session), bottom(&mut session)), (8, expected));
}

#[test]
fn a_search_reads_a_regex_after_a_switch() {
    let mut session = session("a.c abc a(c");
    session.press("C-s a . c");
    assert_eq!(note(&mut session), "1 of 1");
    session.press("M-r");
    assert_eq!(bottom(&mut session), ("Regex search: a.c".into(), "1 of 3".into()));
    session.press("DEL DEL (");
    let expected = ("Regex search: a(".into(), "Unclosed group".into());
    assert_eq!((head(&session), bottom(&mut session)), (0, expected));
    session.press("M-r");
    assert_eq!((head(&session), note(&mut session).as_str()), (10, "1 of 1"));
    session.press("M-r C-r");
    assert_eq!(bottom(&mut session).0, "Regex search backward: a(");
}

#[test]
fn the_word_at_the_cursor_goes_into_the_input() {
    let mut session = session("let HashMap.new = hash_map;\nhashmap.new");
    session.press("M-f C-f C-s C-w");
    assert_eq!(bottom(&mut session), ("Search: hashmap".into(), "1 of 2".into()));
    session.press("C-w");
    assert_eq!(bottom(&mut session), ("Search: hashmap.new".into(), "1 of 2".into()));
    session.press("C-g C-r C-w");
    assert_eq!((head(&session), note(&mut session).as_str()), (4, "1 of 2"));
    session.press("C-w");
    assert_eq!((head(&session), note(&mut session).as_str()), (4, "1 of 2"));
    // The line ends after the second match.
    session.press("C-s C-w C-w");
    assert_eq!(bottom(&mut session), ("Search: hashmap.new".into(), "2 of 2".into()));
}

#[test]
fn a_word_for_a_regex_or_with_its_case_stays_itself() {
    let mut session = session("aXb(c) axb(c)");
    session.press("C-s M-r a X C-w C-w");
    assert_eq!(bottom(&mut session), (r"Regex search: aXb\(c".into(), "1 of 1".into()));
}

#[test]
fn a_paste_and_a_tab_go_into_the_input() {
    let mut session = session("one\ttwo\none");
    session.press("C-s C-y C-S-v");
    assert_eq!(session.effects, [Effect::Paste, Effect::Paste]);
    session.editor.paste("one\r\ntwo");
    assert_eq!(bottom(&mut session), ("Search: one".into(), "1 of 2".into()));
    session.press("TAB");
    assert_eq!(bottom(&mut session), ("Search: one    ".into(), "1 of 1".into()));
    assert_eq!((head(&session), session.text().as_str()), (4, "one\ttwo\none"));
    session.press("C-g C-s");
    session.editor.paste_at(Some((0, 0)), "two");
    assert_eq!((head(&session), note(&mut session).as_str()), (7, "1 of 1"));
}

#[test]
fn a_click_ends_the_search() {
    let mut session = session("one two three");
    session.press("C-s t w o");
    session.editor.click(0, 12, false);
    assert_eq!((head(&session), session.editor.prompt()), (12, None));
    session.press("M-,");
    assert_eq!(head(&session), 0);
}

#[test]
fn a_row_has_its_matches() {
    let mut session = session("o\to one\nno o\u{65e5}o\n\n");
    session.press("C-s o");
    let first = vec![(0, 1, true), (4, 5, false), (6, 7, false)];
    let second = vec![(1, 2, false), (3, 4, false), (6, 7, false)];
    assert_eq!(found(&mut session), [first, second, Vec::new(), Vec::new()]);
    session.press("DEL M-r ( o | \u{65e5} ) + | \\ n");
    // A match that covers a line ending has one cell after the line.
    let first = vec![(0, 1, true), (4, 5, false), (6, 7, false), (9, 10, false)];
    let second = vec![(1, 2, false), (3, 7, false), (7, 8, false)];
    assert_eq!(found(&mut session), [first, second, vec![(0, 1, false)], Vec::new()]);
}

#[test]
fn a_match_over_an_edge_has_its_visible_cells() {
    let mut session = session(&format!("{}abcdef", "x".repeat(60)));
    session.press("C-s x c");
    assert_eq!(note(&mut session), "No match");
    session.press("C-g C-s x a b c d");
    assert_eq!(found(&mut session), [[(34, 39, true)]]);
    session.press("DEL DEL DEL DEL DEL M-r [ a - f ] $ | x +");
    let cells = found(&mut session);
    assert_eq!(cells, [[(0, 39, true)]]);
}

#[test]
fn a_search_in_a_listing_marks_the_names() {
    let mut session = listing();
    session.editor.screen(20, 60);
    session.press("C-s b 1 0");
    let screen = session.editor.screen(20, 60);
    assert_eq!((screen.note.as_str(), screen.rows[4].cursors.as_slice()), ("1 of 1", &[5][..]));
    let cells = Found { cells: 2..5, index: 0, is_current: true };
    assert_eq!(screen.rows[4].found, [cells]);
    assert!(line(&screen.rows[4]).starts_with("  b10.rs"));
    session.press("RET RET");
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path: "/home/work/b10.rs".into() });
}

#[test]
fn a_search_follows_a_change_of_the_document() {
    let mut session = session("one two two");
    session.press("C-f C-x C-s");
    let format = session.calls.last().unwrap().id;
    session.press("C-s t w o C-s");
    assert_eq!((head(&session), note(&mut session).as_str()), (11, "2 of 2"));
    let change = Change::new(vec![Edit::new(0..0, "two ")]).unwrap();
    session.reply(format, Ok(Answer::Change(change)));
    assert_eq!((head(&session), note(&mut session).as_str()), (15, "3 of 3"));
    let last = vec![(0, 3, false), (8, 11, false), (12, 15, true)];
    assert_eq!(found(&mut session), [last]);
    session.press("C-s");
    assert_eq!(head(&session), 3);
    session.press("C-g");
    assert_eq!(head(&session), 5);
}

#[test]
fn a_search_ends_with_its_file() {
    let mut session = session("one two");
    session.open(FileId(1), "/b.rs", "two");
    session.press("x C-x k s");
    let format = session.calls.last().unwrap().id;
    session.press("C-s t w");
    session.reply(format, Ok(Answer::Change(Change::default())));
    assert!(session.editor.prompt().is_some());
    session.answer(Ok(Answer::Done));
    assert_eq!((session.editor.prompt(), session.editor.name(), head(&session)), (None, "a.rs", 0));
}

#[test]
fn a_file_that_opens_during_a_search_waits_for_its_end() {
    let start = || {
        let mut session = session("one two");
        session.press("C-s t");
        let open = session.request("/b.rs");
        let path = "/b.rs".into();
        session.reply(open, Ok(Answer::Opened { file: FileId(1), path, text: "b".into() }));
        assert_eq!(session.editor.name(), "a.rs");
        session
    };
    for (keys, name) in [("RET", "b.rs"), ("C-f", "b.rs"), ("C-x", "a.rs"), ("C-x C-g", "b.rs")] {
        let mut session = start();
        session.press(keys);
        assert_eq!(session.editor.name(), name, "{keys}");
    }
    let mut session = start();
    session.editor.click(0, 0, false);
    assert_eq!(session.editor.name(), "b.rs");
}

#[test]
fn late_documentation_does_not_take_the_keys_of_a_search() {
    let mut session = session("one two");
    session.press("C-h .");
    let describe = session.calls.last().unwrap().id;
    session.press("C-s");
    let title = "fn one()".into();
    session.reply(describe, Ok(Answer::Description { title, text: Vec::new() }));
    session.press("t w");
    assert_eq!((head(&session), note(&mut session).as_str()), (6, "1 of 1"));
}

#[test]
fn the_help_is_searched_and_the_shell_gets_its_keys() {
    let mut session = session("one two");
    session.press("C-h .");
    session.answer(Ok(Answer::Description { title: "fn one()".into(), text: Vec::new() }));
    session.press("C-s o n e");
    let Screen { note, documentation, .. } = screen(&mut session);
    assert_eq!((note.as_str(), documentation.unwrap().rows[0].found.len()), ("1 of 1", 1));
    session.press("RET q C-x t");
    session.answer(Ok(Answer::Terminal { terminal: TerminalId(0) }));
    session.calls.clear();
    session.press("C-s C-r");
    let typed = |byte| Call::Type { terminal: TerminalId(0), bytes: vec![byte] };
    let calls: Vec<_> = session.calls.iter().map(|request| request.call.clone()).collect();
    assert_eq!(calls, [typed(0x13), typed(0x12)]);
    let (text, cursors) = (session.text(), session.editor.document().selections().clone());
    for command in
        ["search", "go-to-line", "end-of-file", "select-all", "cut-to-end-of-line", "undo"]
    {
        session.press("M-x");
        session.write(command);
        session.press("RET");
        assert_eq!(session.editor.message(), "Press C-x o to switch to the file first");
        assert_eq!(
            (session.text(), session.editor.document().selections()),
            (text.clone(), &cursors)
        );
    }
    session.press("C-x o C-s t");
    session.editor.click_pane(None);
    assert_eq!(session.editor.prompt(), None);
    session.editor.hear(Event::Ended { terminal: TerminalId(0) });
    assert_eq!(head(&session), 5);
}

#[test]
fn only_a_search_that_scrolls_glides() {
    let mut session = long();
    session.editor.set_motion(true);
    session.press("C-s t e n");
    assert_eq!(screen(&mut session).moves, Moves::default());
    session.press("C-s");
    let glide = screen(&mut session);
    assert!(glide.moves.text.is_some());
    assert_eq!(glide.below.iter().filter(|row| !row.found.is_empty()).count(), 1);
}

#[test]
fn a_line_number_jumps_there_and_back() {
    let mut session = long();
    session.press("C-f M-g g");
    assert_eq!(session.editor.prompt().unwrap().label, "Go to line: ");
    session.write("50");
    session.press("RET");
    let screen = screen(&mut session);
    assert_eq!((screen.mode.place, screen.rows[0].line), (Some((50, 1)), 46));
    session.press("M-,");
    assert_eq!(head(&session), 1);
}

#[test]
fn a_line_number_can_have_a_column_and_stays_in_the_file() {
    for (input, place) in [
        ("2:3", (2, 3)),
        (" 2 ", (2, 1)),
        ("2:99", (2, 6)),
        ("0", (1, 1)),
        ("0:0", (1, 1)),
        ("4", (3, 3)),
        ("99999999999999999999999:1", (3, 3)),
    ] {
        let mut session = session("one\nthree\nxy");
        session.press("M-g M-g");
        session.write(input);
        session.press("RET");
        assert_eq!(screen(&mut session).mode.place, Some(place), "{input}");
    }
}

#[test]
fn a_wrong_line_number_moves_nothing() {
    for input in ["abc", "1:", ":1", "1:2:3", "-1", "+1", "1.5"] {
        let mut session = session("one\ntwo");
        session.press("C-f M-g g");
        session.write(input);
        session.press("RET");
        assert_eq!(session.editor.message(), format!("Not a line number: {input}"));
        assert_eq!(head(&session), 1);
    }
}

#[test]
fn a_jump_to_a_line_extends_the_selection_of_the_mark() {
    let mut session = session("one\ntwo\nthree");
    session.press("C-f C-SPC M-g g 3 RET");
    assert_eq!(selections(&session), [(1, 8)]);
}

#[test]
fn a_file_that_waited_for_a_search_appears_after_a_click_beside_the_text_or_a_new_width() {
    for way in ["a click on the pane", "a selection in the pane", "the mode line", "the width"] {
        let mut session = session("one two");
        session.press("C-h .");
        session.answer(Ok(Answer::Description { title: "one".into(), text: Vec::new() }));
        // Only a search in the pane ends with the width.
        session.press(if way == "the width" { "C-s n" } else { "C-x o C-s t" });
        let open = session.request("/b.rs");
        let path = "/b.rs".into();
        session.reply(open, Ok(Answer::Opened { file: FileId(1), path, text: "b".into() }));
        assert_eq!((note(&mut session).as_str(), session.editor.name()), ("1 of 1", "a.rs"));
        let effects = match way {
            "a click on the pane" => session.editor.click_pane(None),
            "a selection in the pane" => {
                session.editor.select_in_pane(0, 1);
                Vec::new()
            }
            "the mode line" => session.editor.click_mode(),
            _ => session.editor.set_size(12, 30),
        };
        session.take(effects);
        assert_eq!((session.editor.prompt(), session.editor.name()), (None, "b.rs"), "{way}");
    }
}

#[test]
fn a_line_number_belongs_to_the_file_of_its_prompt() {
    let mut session = session("one\ntwo\nthree");
    session.open(FileId(1), "/b.rs", "four\nfive\nsix");
    session.press("x C-x k s");
    let format = session.calls.last().unwrap().id;
    session.press("M-g g 3");
    session.reply(format, Ok(Answer::Change(Change::default())));
    session.answer(Ok(Answer::Done));
    assert_eq!(session.editor.name(), "a.rs");
    session.press("RET");
    assert_eq!((head(&session), session.text().as_str()), (0, "one\ntwo\nthree"));
    assert_eq!(session.editor.message(), "The line number was for another document");
}

#[test]
fn late_documentation_does_not_take_a_line_number() {
    let mut session = session("one\ntwo\nthree");
    session.press("C-h .");
    let describe = session.calls.last().unwrap().id;
    session.press("M-g g 3");
    let text = vec![Passage { text: "The number 1".into(), ..Passage::default() }];
    session.reply(describe, Ok(Answer::Description { title: "one".into(), text }));
    session.press("RET");
    assert_eq!(head(&session), 8);
}

#[test]
fn a_question_of_the_window_ends_the_search_at_its_match() {
    let mut session = session("one two and two");
    session.press("x C-s t w o");
    // The button of the window that closes it.
    let effects = session.editor.run(Command::Quit);
    session.take(effects);
    session.press("n");
    assert_eq!((head(&session), session.editor.prompt()), (8, None));
    session.press("C-s C-s");
    assert_eq!(bottom(&mut session), ("Search: two".into(), "2 of 2".into()));
    session.press("C-g M-,");
    assert_eq!(head(&session), 1);
}

#[test]
fn a_word_with_a_capital_that_has_no_single_lowercase_letter_is_found() {
    let mut session = session("\u{130}zmir");
    session.press("C-s C-w");
    assert_eq!(note(&mut session), "1 of 1");
}

#[test]
fn a_canceled_search_returns_to_its_line_after_a_reload() {
    let mut session = session("one\ntwo\nthree\n");
    let effects = session.editor.hear(Event::DiskChanged { file: FileId(0), is_gone: false });
    session.take(effects);
    let reload = session.calls.last().unwrap().id;
    session.press("C-n C-s t h r");
    session.reply(reload, Ok(Answer::Text("one\nnew\ntwo\nthree\n".into())));
    session.press("C-g");
    // Without the search, the cursor stays on its line too.
    assert_eq!(screen(&mut session).mode.place, Some((3, 1)));
}

#[test]
fn a_canceled_search_does_not_scroll_after_a_reload() {
    let mut session = long();
    session.press("M-g g 5 0 RET");
    let effects = session.editor.hear(Event::DiskChanged { file: FileId(0), is_gone: false });
    session.take(effects);
    let reload = session.calls.last().unwrap().id;
    session.press("C-s l i n e");
    assert_eq!(first_line(&mut session), 46);
    let new = format!("{}{}", "new\n".repeat(20), session.text());
    session.reply(reload, Ok(Answer::Text(new)));
    assert_eq!(first_line(&mut session), 66);
    session.press("C-g");
    assert_eq!((screen(&mut session).mode.place, first_line(&mut session)), (Some((70, 1)), 66));
}

#[test]
fn a_match_that_moves_with_a_change_stays_the_current_one() {
    let mut session = session("a {\nfoo();\nfoo();\n}");
    session.press("M-> C-x C-s");
    let format = session.calls.last().unwrap().id;
    session.press("C-r f o o");
    assert_eq!(note(&mut session), "2 of 2");
    let edits = vec![Edit::new(4..4, "\t"), Edit::new(11..11, "\t")];
    session.reply(format, Ok(Answer::Change(Change::new(edits).unwrap())));
    assert_eq!(note(&mut session), "2 of 2");
}

#[test]
fn a_canceled_search_in_a_listing_returns_to_its_file() {
    let mut session = listing();
    session.press("C-n C-n");
    assert_eq!(here(&session), "b9.rs");
    session.press("g");
    let list = session.last(|call| matches!(call, Call::List { .. }));
    session.press("C-s r s C-s");
    assert_eq!((note(&mut session).as_str(), here(&session).as_str()), ("3 of 3", "b10.rs"));
    let new = items().into_iter().chain([file("a-long-name.rs", 1, 1)]).collect();
    session.reply(list, Ok(listed("/home/work", new)));
    assert_eq!((note(&mut session).as_str(), here(&session).as_str()), ("4 of 4", "b10.rs"));
    session.press("C-g");
    assert_eq!(here(&session), "b9.rs");
}

#[test]
fn a_preview_that_is_read_again_keeps_the_search_at_a_match() {
    let mut session = listing();
    session.press("C-n C-o");
    session.answer(Ok(Answer::Text("one\ntwo\n".into())));
    session.press("C-x o");
    let effects = session.editor.look();
    session.take(effects);
    session.press("C-s t w o");
    let read = session.last(|call| matches!(call, Call::Read { .. }));
    session.reply(read, Ok(Answer::Text("one\ntwo\nthree\n".into())));
    let Screen { note, documentation, .. } = screen(&mut session);
    let place = documentation.unwrap().mode.place;
    assert_eq!((note.as_str(), place), ("1 of 1", Some((2, 4))));
}

#[test]
fn a_match_beyond_an_edge_is_shown_with_its_cursor() {
    let gap = "-".repeat(100);
    for word in ["x", "needle"] {
        let mut session = session(&format!("{gap}{word}{gap}{word}"));
        session.press("C-s");
        session.write(word);
        session.press("C-s");
        assert_eq!(note(&mut session), "2 of 2");
        // The first match is beyond the left edge, and then the second one beyond the right edge.
        for (key, count) in [("C-s", "1 of 2"), ("C-r", "2 of 2")] {
            session.press(key);
            assert_eq!(note(&mut session), count);
            let mut found = found(&mut session).concat().into_iter();
            let current = found.find(|(.., is_current)| *is_current);
            assert_eq!(current.map(|(start, end, _)| end - start), Some(word.len()), "{word}");
        }
    }
}

#[test]
fn a_paste_into_a_search_scrolls_the_preview_to_the_match() {
    let mut session = listing();
    session.press("C-n C-o");
    session.answer(Ok(Answer::Text(format!("{}needle", "-".repeat(100)))));
    session.press("C-x o C-s");
    screen(&mut session);
    session.editor.paste("needle");
    let screen = screen(&mut session);
    let row = &screen.documentation.unwrap().rows[0];
    assert_eq!((screen.note.as_str(), row.cursors.len(), row.found.len()), ("1 of 1", 1, 1));
}

#[test]
fn a_match_in_the_path_of_a_listing_hides_no_name() {
    let mut session = listing();
    let shown = lines(&mut session);
    session.press("C-s / w o r k");
    assert_eq!(lines(&mut session), shown);
    let first = session.editor.screen(20, 60).rows.remove(0);
    assert_eq!((line(&first).as_str(), first.cursors.as_slice()), ("  /home/work:", &[12][..]));
    assert_eq!(first.found, [Found { cells: 7..12, index: 0, is_current: true }]);
    // A narrow window shows the end of the path.
    session.editor.set_size(20, 10);
    let first = session.editor.screen(20, 10).rows.remove(0);
    assert_eq!((line(&first).as_str(), first.cursors.as_slice()), ("  \u{2026}e/work:", &[9][..]));
    assert_eq!(first.found, [Found { cells: 4..9, index: 0, is_current: true }]);
    session.press("RET");
    session.editor.click(0, 5, false);
    assert_eq!(session.editor.screen(20, 10).rows[0].cursors, [5]);
    assert_eq!(head(&session), 6);
}

#[test]
fn a_new_name_in_a_listing_has_its_mark_while_the_renames_are_shown() {
    // The second key shows all columns of `ls -l`, where the new name is directly after the old one.
    for key in ["n", "( n"] {
        let mut session = listing();
        lines(&mut session);
        session.press(key);
        session.press("C-x C-q");
        session.write("zebra-");
        session.press("C-c C-c");
        let (from, to) = ("/home/work/a.rs".into(), "/home/work/zebra-a.rs".into());
        session.answer(Ok(Answer::Plan(vec![Step::Move { from, to }])));
        session.press("C-s z e b r a");
        let row = session.editor.screen(20, 60).rows.remove(2);
        let text = line(&row);
        assert_eq!(text.split_whitespace().last(), Some("zebra-a.rs"));
        let start = text.chars().position(|character| character == 'z').unwrap();
        let cells = start..start + 5;
        assert_eq!(row.cursors, [cells.end]);
        assert_eq!(row.found, [Found { cells, index: 0, is_current: true }]);
    }
}
