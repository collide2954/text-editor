#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::time::Duration;

use text_editor_protocol::{
    Answer, Call, Difference, Event, Fault, FileId, Kind, Language, Reply, Request, ServerId,
    ServerState, Service, Span,
};
use text_editor_window::{Editor, Effect, Fringe, Novelty, Rgb, Row, Screen, Swatch};

fn editor(text: &str) -> Editor {
    editor_of("/work/a.rs", text)
}

fn editor_of(path: &str, text: &str) -> Editor {
    let mut editor = Editor::default();
    let effects = editor.open(path);
    let [Effect::Send(request)] = effects.as_slice() else { panic!("{effects:?}") };
    let answer = Answer::Opened { file: FileId(0), path: path.into(), text: text.to_owned() };
    editor.receive(Reply { id: request.id, result: Ok(answer) });
    editor
}

fn press(editor: &mut Editor, keys: &str) {
    for key in keys.split(' ') {
        editor.press(key.parse().unwrap());
    }
}

fn mode(editor: &mut Editor) -> String {
    editor.screen(5, 40).mode.to_string()
}

fn lines(screen: &Screen) -> Vec<usize> {
    screen.rows.iter().map(|row| row.line).collect()
}

fn selected(screen: &Screen, row: usize) -> (usize, usize) {
    let [range] = screen.rows[row].selected.as_slice() else { panic!("not one range") };
    (range.start, range.end)
}

#[test]
fn a_row_shows_its_line_and_its_cursor() {
    let mut editor = editor("one\ntwo");
    press(&mut editor, "down right");
    let screen = editor.screen(5, 40);
    assert_eq!(lines(&screen), [1, 2]);
    assert_eq!(screen.rows[1].text(), "two");
    assert_eq!(screen.rows[1].cursors, [1]);
    assert!(screen.rows[1].is_current && !screen.rows[0].is_current);
}

#[test]
fn a_tab_and_a_wide_letter_take_their_cells() {
    let mut editor = editor("a\t漢b");
    press(&mut editor, "end");
    let row = &editor.screen(1, 40).rows[0];
    assert_eq!(row.text(), "a   漢b");
    assert_eq!(row.cursors, [7]);
}

#[test]
fn a_color_value_is_a_swatch_with_parts_of_its_own() {
    let mut editor = editor("\u{6f22} = #3584e4;\n#ffffff");
    let screen = editor.screen(2, 40);
    let row = &screen.rows[0];
    let parts: Vec<_> = row.parts.iter().map(|part| (part.cell, part.text.as_str())).collect();
    assert_eq!(parts, [(0, "\u{6f22} = "), (5, "#3584e4"), (12, ";")]);
    assert_eq!(row.swatches, [Swatch { cells: 5..12, color: Rgb(0x35, 0x84, 0xe4) }]);
    assert_eq!(screen.rows[1].swatches, [Swatch { cells: 0..7, color: Rgb(255, 255, 255) }]);
}

#[test]
fn a_swatch_at_an_edge_of_the_window_is_cut() {
    let mut editor = editor("a = #3584e4;");
    editor.set_size(1, 8);
    let row = editor.screen(1, 8).rows.remove(0);
    assert_eq!(row.swatches, [Swatch { cells: 4..8, color: Rgb(0x35, 0x84, 0xe4) }]);
    press(&mut editor, "end");
    let row = editor.screen(1, 8).rows.remove(0);
    let [Swatch { cells, .. }] = row.swatches.as_slice() else { panic!("{row:?}") };
    assert_eq!((cells.start, row.parts[0].cell), (0, 0));
    assert_eq!(row.parts[0].text.len(), cells.end);
}

#[test]
fn a_selection_covers_cells_and_the_line_end() {
    let mut editor = editor("one\n\ntwo");
    press(&mut editor, "right C-SPC M->");
    let screen = editor.screen(5, 40);
    assert_eq!(selected(&screen, 0), (1, 4));
    assert_eq!(selected(&screen, 1), (0, 1));
    assert_eq!(selected(&screen, 2), (0, 3));
}

#[test]
fn the_text_follows_the_cursor_and_no_more_than_it_must() {
    let text = (1..=101).map(|line| line.to_string()).collect::<Vec<_>>().join("\n");
    let mut editor = editor(&text);
    assert_eq!(lines(&editor.screen(10, 40))[0], 1);
    press(&mut editor, "M->");
    let screen = editor.screen(10, 40);
    assert_eq!(*lines(&screen).last().unwrap(), 101);
    press(&mut editor, "up");
    assert_eq!(lines(&editor.screen(10, 40)), lines(&screen));
}

/// The new and changed lines, and those after or before a gap.
fn git(editor: &mut Editor) -> Vec<(Option<Novelty>, bool, bool)> {
    let rows = editor.screen(5, 40).rows;
    let marks = |Fringe { novelty, is_after_deleted, is_before_deleted, .. }| {
        (novelty, is_after_deleted, is_before_deleted)
    };
    rows.into_iter().map(|row| marks(row.fringe)).collect()
}

#[test]
fn lines_that_differ_from_the_staged_text_have_marks() {
    let mut editor = editor("one\ntwo\nthree");
    let list = [(0..1, 0), (1..2, 3), (3..3, 1)];
    let list = list.map(|(lines, removed)| Difference { lines, removed }).to_vec();
    let tell = |edits| Event::Differences { file: FileId(0), edits, differences: list.clone() };
    editor.hear(tell(0));
    let (new, changed) =
        ((Some(Novelty::New), false, false), (Some(Novelty::Changed), false, false));
    assert_eq!(git(&mut editor), [new, changed, (None, false, true)]);
    press(&mut editor, "RET");
    let moved = [new, new, changed, (None, false, true)];
    assert_eq!(git(&mut editor), moved);
    editor.hear(tell(0));
    assert_eq!(git(&mut editor), moved);
    editor.hear(tell(1));
    assert_eq!(git(&mut editor), [new, changed, (None, false, false), (None, true, false)]);
}

#[test]
fn a_line_with_an_error_or_a_cut_has_a_mark() {
    let mut editor = editor("one two\n\nthree");
    let fault = |start, end, is_error| Fault { start, end, is_error, message: "bad".into() };
    let faults = vec![fault(0, 12, true), fault(1, 2, false), fault(9, 12, false)];
    editor.hear(Event::Faults { file: FileId(0), index: 0, edits: 0, faults });
    let mut marks = |keys| {
        press(&mut editor, keys);
        let rows = editor.screen(5, 5).rows;
        rows.iter().map(|row| (row.fringe.has_error, row.fringe.is_cut)).collect::<Vec<_>>()
    };
    let (error, warning) = (Some(true), Some(false));
    let start = [(error, [false, true]), (None, [false, false]), (warning, [false, false])];
    assert_eq!(marks("home"), start);
    let end = [(error, [true, false]), (None, [false, false]), (warning, [true, false])];
    assert_eq!(marks("end"), end);
}

#[test]
fn the_bracket_at_the_cursor_and_its_partner_have_marks() {
    let mut editor = editor("f(a[0], \")\", {\n})\n)");
    let string = Span { start: 8, end: 11, kind: Kind::Text };
    let lines = vec![vec![string], Vec::new(), Vec::new()];
    editor.hear(Event::Colors { file: FileId(0), edits: 0, first: 0, removed: 0, lines });
    let mut marks = |keys| {
        press(&mut editor, keys);
        let rows = editor.screen(9, 40).rows;
        let all = rows
            .iter()
            .flat_map(|row| row.brackets.iter().map(|cells| (row.line, cells.start, cells.len())));
        all.collect::<Vec<_>>()
    };
    assert_eq!(marks("home"), []);
    // The one in the string does not count.
    let outer = [(1, 1, 1), (2, 1, 1)];
    assert_eq!(marks("right"), outer);
    assert_eq!(marks("right"), outer);
    assert_eq!(marks("right"), [(1, 3, 1), (1, 5, 1)]);
    // Between two brackets, the one that opens has priority over the one that closes.
    assert_eq!(marks("end"), [(1, 13, 1), (2, 0, 1)]);
    assert_eq!(marks("down home right"), [(1, 13, 1), (2, 0, 1)]);
    assert_eq!(marks("right"), outer);
    // A bracket without a partner has no mark, and neither has a selection.
    assert_eq!(marks("down home"), []);
    assert_eq!(marks("up S-right"), []);
}

#[test]
fn the_wheel_moves_the_text_and_leaves_the_cursor() {
    let text = "x\n".repeat(100);
    let mut editor = editor(&text);
    editor.screen(10, 40);
    editor.scroll(5);
    let screen = editor.screen(10, 40);
    assert_eq!(lines(&screen)[0], 6);
    assert_eq!(editor.document().selections().primary().head, 0);
    editor.scroll(-99);
    assert_eq!(lines(&editor.screen(10, 40))[0], 1);
}

#[test]
fn a_long_line_scrolls_sideways_with_the_cursor() {
    let mut editor = editor(&"0123456789".repeat(5));
    press(&mut editor, "end");
    let screen = editor.screen(2, 20);
    assert!(screen.rows[0].cursors[0] < 20);
    assert!(screen.rows[0].text().ends_with('9'));
    press(&mut editor, "home");
    assert!(editor.screen(2, 20).rows[0].text().starts_with('0'));
}

#[test]
fn a_click_puts_the_cursor_there() {
    let mut editor = editor("one\na\tb");
    editor.screen(5, 40);
    editor.click(1, 4, false);
    assert_eq!(editor.document().selections().primary().head, 6);
    editor.click(0, 1, true);
    assert_eq!(editor.document().selections().primary().range(), 1..6);
    editor.click(9, 99, false);
    assert_eq!(editor.document().selections().primary().head, 7);
}

#[test]
fn the_mode_line_names_the_file_its_state_and_the_place() {
    let mut editor = editor("one\ntwo");
    press(&mut editor, "down right");
    assert_eq!(mode(&mut editor), "U:---  a.rs  All  (2,2)  (Text)");
    press(&mut editor, "x");
    assert_eq!(mode(&mut editor), "U:**-  a.rs  All  (2,3)  (Text)");
}

#[test]
fn the_mode_line_tells_the_part_of_the_text() {
    let mut editor = editor(&"x\n".repeat(99));
    let mut part = |keys| {
        press(&mut editor, keys);
        editor.screen(5, 40).mode.part
    };
    assert_eq!([part("left"), part("next next"), part("M->")], ["Top", "6%", "Bot"]);
}

#[test]
fn the_mode_line_shows_what_the_host_tells() {
    let mut editor = editor("one");
    let file = FileId(0);
    editor.hear(Event::Branch { file, branch: Some("main".into()) });
    let language = Language { name: "Rust".into(), ..Language::default() };
    editor.hear(Event::Language { file, language: Some(language) });
    let kept = |has_windows_line_ends, is_read_only| Event::Kept {
        file,
        has_windows_line_ends,
        is_read_only,
    };
    editor.hear(kept(true, false));
    let fault = |start| Fault { start, end: 3, is_error: start < 2, message: "bad".into() };
    editor.hear(Event::Faults { file, index: 0, edits: 0, faults: vec![fault(0), fault(2)] });
    let shown = "U(DOS)---  a.rs  All  (1,1)  Git:main  (Rust)  1 error";
    assert_eq!(mode(&mut editor), shown);
    editor.hear(kept(false, true));
    editor.hear(Event::Faults { file, index: 0, edits: 0, faults: vec![fault(0), fault(1)] });
    assert_eq!(mode(&mut editor), "U:%%-  a.rs  All  (1,1)  Git:main  (Rust)  2 errors");
    press(&mut editor, "x");
    assert!(mode(&mut editor).starts_with("U:%*-"));
}

fn service_of(index: usize, program: &str, service: Service) -> Event {
    Event::Service { file: FileId(0), index, program: program.into(), service }
}

#[test]
fn the_mode_line_shows_each_language_server_with_its_state() {
    let mut editor = editor("one");
    let servers = [Service::Server(ServerId(1)), Service::Server(ServerId(2))];
    let language = Language { name: "Python".into(), ..Language::default() };
    editor.hear(Event::Language { file: FileId(0), language: Some(language) });
    editor.hear(service_of(1, "ruff", servers[1]));
    editor.hear(service_of(0, "ty", servers[0]));
    let ready = Event::ServerState { server: ServerId(1), state: ServerState::Ready };
    editor.hear(ready.clone());
    assert!(mode(&mut editor).ends_with("(Python)  [ty]  [ruff: starting]"));
    editor.hear(service_of(1, "ruff", Service::NotAllowed));
    assert!(mode(&mut editor).ends_with("(Python)  [ty]  [ruff: not allowed]"));
}

#[test]
fn the_mode_line_shows_the_language_server_and_its_state() {
    let mut editor = editor("one");
    let file = FileId(0);
    let service = |service| service_of(0, "/bin/server", service);
    let state = |id, state| Event::ServerState { server: ServerId(id), state };
    let start = "U:---  a.rs  All  (1,1)  (Rust)";
    let language = Language { name: "Rust".into(), ..Language::default() };
    editor.hear(Event::Language { file, language: Some(language) });
    assert_eq!(mode(&mut editor), start);
    let first = Service::Server(ServerId(1));
    for (event, text, is_off) in [
        (service(Service::NotAllowed), "[server: not allowed]", true),
        (service(Service::NotTrusted), "[server: not trusted]", true),
        (service(first), "[server: starting]", false),
        (state(1, ServerState::Ready), "[server]", false),
        (state(1, ServerState::Loading), "[server: loading]", false),
        // The server of another project.
        (state(2, ServerState::Ready), "[server: loading]", false),
        (state(1, ServerState::Ended), "[server: not running]", true),
        (service(Service::Server(ServerId(2))), "[server]", false),
        (service(Service::Off), "[server: not running]", true),
    ] {
        editor.hear(event);
        assert_eq!(mode(&mut editor), format!("{start}  {text}"));
        assert_eq!(editor.screen(20, 40).mode.servers[0].is_off, is_off, "{text}");
    }
    editor.hear(Event::Language { file, language: None });
    assert_eq!(mode(&mut editor), "U:---  a.rs  All  (1,1)  (Text)");
}

#[test]
fn a_lost_host_leaves_no_language_server() {
    let mut editor = editor("one");
    let service = Service::Server(ServerId(1));
    editor.hear(service_of(0, "server", service));
    editor.hear(Event::ServerState { server: ServerId(1), state: ServerState::Ready });
    assert!(mode(&mut editor).ends_with("  [server]"));
    editor.disconnect("The host ended", Duration::ZERO);
    assert!(mode(&mut editor).ends_with("  [server: not running]"));
}

#[test]
fn only_the_pane_with_the_cursor_has_a_bright_mode_line() {
    let mut editor = editor("one");
    assert!(editor.screen(20, 40).mode.is_active);
    press(&mut editor, "C-x t");
    let screen = editor.screen(20, 40);
    let terminal = screen.terminal.unwrap().mode();
    assert_eq!(terminal.to_string(), "U:%*-  *terminal*  Bot  (Terminal)");
    assert!(terminal.is_active && !screen.mode.is_active);
}

#[test]
fn the_host_looks_again_when_the_window_gets_the_focus() {
    assert_eq!(Editor::default().look(), []);
    let effects = editor("one").look();
    assert!(matches!(effects.as_slice(), [Effect::Send(Request { call: Call::Look, .. })]));
}

#[test]
fn the_bottom_line_shows_the_prompt_the_chord_or_the_message() {
    let mut editor = editor("");
    press(&mut editor, "C-x");
    assert_eq!(editor.screen(5, 40).bottom, "C-x-");
    press(&mut editor, "q");
    assert_eq!(editor.screen(5, 40).bottom, "C-x q is undefined");
    press(&mut editor, "M-x s a v e");
    let screen = editor.screen(5, 40);
    assert_eq!(screen.bottom, "M-x save");
    assert_eq!((screen.bottom_cursor, screen.bottom_label), (Some(8), 4));
    assert_eq!(editor.offers()[0].0, "save");
}

/// Returns the rows above the minibuffer, and the minibuffer itself.
fn lowest(screen: &Screen) -> Vec<String> {
    screen.guide.iter().map(Row::text).chain([screen.bottom.clone()]).collect()
}

/// Resizes the window, and returns its content.
fn sized(editor: &mut Editor, rows: usize, cells: usize) -> Screen {
    editor.set_size(rows, cells);
    editor.screen(rows, cells)
}

#[test]
fn a_message_that_is_too_long_has_more_rows_until_the_next_key() {
    let mut editor = editor("one");
    editor.report("Saved /work/with/a/very/long/path/to/the/file.rs".into());
    let screen = sized(&mut editor, 20, 24);
    assert_eq!(lowest(&screen), ["Saved", "/work/with/a/very/long/p", "ath/to/the/file.rs"]);
    assert!(!screen.has_question);
    assert_eq!(lowest(&sized(&mut editor, 20, 60)).len(), 1, "the line fits into a wide window");
    // A low window has room for one row above the minibuffer, which gets the rest.
    assert_eq!(
        lowest(&sized(&mut editor, 7, 24)),
        ["Saved", "/work/with/a/very/long/path/to/the/file.rs"]
    );
    assert_eq!(lowest(&sized(&mut editor, 3, 24)).len(), 1);
    press(&mut editor, "C-x");
    assert_eq!(lowest(&sized(&mut editor, 20, 24)), ["C-x-"]);
    press(&mut editor, "C-g");
    assert_eq!(sized(&mut editor, 20, 24).guide, []);
}

#[test]
fn a_question_that_is_too_long_has_its_cursor_on_the_last_row() {
    let mut editor = editor("one");
    press(&mut editor, "a C-x k");
    let screen = sized(&mut editor, 20, 40);
    let rows = ["a.rs is not saved. Save it (s),", "discard the changes (d) or cancel (n)? "];
    assert_eq!(lowest(&screen), rows);
    assert_eq!((screen.bottom_cursor, screen.bottom_label), (Some(39), 39));
    assert!(screen.has_question && screen.wants_key);
    let wide = sized(&mut editor, 20, 80);
    assert_eq!(wide.guide, []);
    assert_eq!(wide.bottom_cursor, Some(71));
}

#[test]
fn long_line_numbers_have_more_cells_and_the_text_has_fewer() {
    let lines = |count: usize| "\n".repeat(count - 1) + &"a".repeat(60);
    let shown = |text: &str| {
        let mut editor = editor(text);
        press(&mut editor, "M->");
        let screen = sized(&mut editor, 10, 40);
        let row = screen.rows.last().unwrap();
        (screen.more_digits, *row.cursors.last().unwrap(), row.line)
    };
    let (none, cell, _) = shown(&lines(99_999));
    assert_eq!(none, 0);
    assert_eq!(shown(&lines(100_000)), (1, cell - 1, 100_000));
    assert_eq!(shown(&lines(1_000_000)), (2, cell - 2, 1_000_000));
}

#[test]
fn a_tab_in_a_message_or_a_name_is_shown() {
    let mut editor = editor_of("/a\tfolder/a\tname.rs", "text");
    let mut shown = |message: &str, cells| {
        editor.report(message.into());
        let screen = sized(&mut editor, 20, cells);
        let above: Vec<_> = screen.guide.iter().map(Row::text).collect();
        (above, screen.bottom, screen.mode)
    };
    let (above, bottom, mode) = shown("error:\tbad\tthing", 40);
    assert_eq!((above.len(), bottom.as_str()), (0, "error: bad thing"));
    assert_eq!(
        (mode.name.as_str(), mode.folder.as_str()),
        ("a\u{fffd}name.rs", "/a\u{fffd}folder")
    );
    let (above, bottom, _) = shown("error:\ta\tbad\tthing", 12);
    assert_eq!((above, bottom.as_str()), (vec!["error: a bad".to_owned()], "thing"));
}

/// The message of a save moves the text up, because the cursor is in the last row. A click ends the message,
/// and the text stays under the mouse, so that a small movement selects nothing.
#[test]
fn a_click_during_a_long_message_keeps_the_text_in_its_place() {
    let lines: Vec<_> = (1..=60).map(|line| format!("line {line}")).collect();
    let mut editor = editor(&lines.join("\n"));
    press(&mut editor, "M->");
    let top = sized(&mut editor, 20, 24).top;
    editor.report("Saved /work/with/a/very/long/path/to/the/file.rs".into());
    let screen = sized(&mut editor, 20, 24);
    assert_eq!((screen.top, screen.guide.len()), (top + 2, 2));
    let line = screen.rows[5].line;
    editor.click(5, 3, false);
    let screen = sized(&mut editor, 20, 24);
    assert_eq!((screen.top, screen.guide.len()), (top + 2, 0));
    assert_eq!((screen.rows[5].line, screen.rows[5].cursors.len()), (line, 1));
    editor.click(5, 3, true);
    editor.release();
    press(&mut editor, "Q");
    assert_eq!(editor.document().text().line(line - 1).unwrap(), format!("linQe {line}"));
}
