#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use text_editor_protocol::{Answer, Call, Event, Fault, FileId, Reply, Request};
use text_editor_window::{Editor, Effect, Screen};

fn editor(text: &str) -> Editor {
    let mut editor = Editor::default();
    let effects = editor.open("/work/a.rs");
    let [Effect::Send(request)] = effects.as_slice() else { panic!("{effects:?}") };
    let answer =
        Answer::Opened { file: FileId(0), path: "/work/a.rs".into(), text: text.to_owned() };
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
    assert_eq!([part("left"), part("next next"), part("M->")], ["Top", "2%", "Bot"]);
}

#[test]
fn the_mode_line_shows_what_the_host_tells() {
    let mut editor = editor("one");
    let file = FileId(0);
    editor.hear(Event::Branch { file, branch: Some("main".into()) });
    editor.hear(Event::Language { file, name: Some("Rust".into()) });
    let kept = |has_windows_line_ends, is_read_only| Event::Kept {
        file,
        has_windows_line_ends,
        is_read_only,
    };
    editor.hear(kept(true, false));
    let fault = |start| Fault { start, end: 3, is_error: start < 2, message: "bad".into() };
    editor.hear(Event::Faults { file, edits: 0, faults: vec![fault(0), fault(2)] });
    let shown = "U(DOS)---  a.rs  All  (1,1)  Git:main  (Rust)  1 error";
    assert_eq!(mode(&mut editor), shown);
    editor.hear(kept(false, true));
    editor.hear(Event::Faults { file, edits: 0, faults: vec![fault(0), fault(1)] });
    assert_eq!(mode(&mut editor), "U:%%-  a.rs  All  (1,1)  Git:main  (Rust)  2 errors");
    press(&mut editor, "x");
    assert!(mode(&mut editor).starts_with("U:%*-"));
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
    assert_eq!(editor.screen(5, 40).bottom, "C-x q has no command");
    press(&mut editor, "M-x s a v e");
    let screen = editor.screen(5, 40);
    assert_eq!(screen.bottom, "Command: save");
    assert_eq!(screen.bottom_cursor, Some(13));
    assert_eq!(screen.choices[0].0, "save");
}
