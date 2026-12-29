//! The last session, which `restore-session` brings back in a new window.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;
#[path = "session/window.rs"]
mod window;

use std::mem::take;
use std::time::Duration;

use session::listing::{file, listed};
use tempfile::TempDir;
use text_editor_protocol::{Answer, Call, Event, FileId, Problem, Request, TerminalId};
use text_editor_text::Place;
use text_editor_window::Extent;
use window::{Window, data};

const B: FileId = FileId(2);
const C: FileId = FileId(3);
const ROWS: usize = 20;
const CELLS: usize = 200;

/// A pane with its file, its size, its first visible line and its cursor.
type Shown = (String, Extent, usize, Place);

/// A text with 100 numbered lines.
fn numbers() -> String {
    (1..=100).map(|number| number.to_string()).collect::<Vec<_>>().join("\n")
}

fn frame(window: &mut Window) -> text_editor_window::Screen {
    window.session.editor.set_size(ROWS, CELLS);
    window.session.editor.screen(ROWS, CELLS)
}

fn cursor(window: &Window) -> Place {
    let document = window.session.editor.document();
    document.text().place(document.selections().cursor())
}

/// Returns the current pane and the ones after it.
fn panes(window: &mut Window) -> Vec<Shown> {
    let count = frame(window).others.len() + 1;
    let mut all = Vec::new();
    for _ in 0..count {
        let screen = frame(window);
        let extent = screen.layout.find(text_editor_window::Slot::File(screen.pane)).unwrap();
        all.push((screen.mode.name, extent, screen.top, cursor(window)));
        window.press("C-x o");
    }
    all
}

fn go_to_line(window: &mut Window, line: &str) {
    window.press("M-g g");
    window.write(line);
    window.press("RET");
    frame(window);
}

/// Runs the command, without the answers of the host.
fn ask(window: &mut Window) {
    window.session.calls.clear();
    window.press("M-x");
    window.write("restore-session");
    window.press("RET");
    window.hear();
}

/// Answers a request of the command as a host with these files.
fn answer(window: &mut Window, Request { id, call }: Request, disk: &[(&str, &str)]) {
    match call {
        Call::Open { path } => {
            let place = disk.iter().position(|(own, _)| *own == path);
            let file = FileId(100 + u32::try_from(id).unwrap());
            let text = place.map_or("", |place| disk[place].1).to_owned();
            window.reply(id, Ok(Answer::Opened { file, path, text }));
            if place.is_none() {
                window.session.editor.hear(Event::New { file, folder: None });
            }
        }
        Call::Hello { version } => window.reply(id, Ok(Answer::Hello { version })),
        call => window.session.calls.push(Request { id, call }),
    }
}

fn restore(window: &mut Window, disk: &[(&str, &str)]) {
    ask(window);
    for request in take(&mut window.session.calls) {
        answer(window, request, disk);
    }
}

fn restored(data: &TempDir, disk: &[(&str, &str)]) -> Window {
    let mut window = Window::new(data);
    restore(&mut window, disk);
    window
}

/// Goes to the first file that `C-x b` offers, and returns its name.
fn next_file(window: &mut Window) -> String {
    window.press("C-x b RET");
    frame(window).mode.name
}

#[test]
fn panes_and_cursors_come_back() {
    let data = data();
    let text = numbers();
    let disk = [("/a.rs", text.as_str()), ("/b.rs", text.as_str())];
    let mut window = Window::with(&data, "/a.rs", &text);
    go_to_line(&mut window, "50:2");
    window.press("C-x 3 C-x o");
    window.open(B, "/b.rs", &text);
    go_to_line(&mut window, "70");
    window.press("C-x 2 C-x o");
    go_to_line(&mut window, "10");
    window.session.editor.move_border(0, 50, 197);
    let old = panes(&mut window);
    assert_eq!(old.len(), 3);
    let names: Vec<_> = old.iter().map(|(name, ..)| name.as_str()).collect();
    assert_eq!(names, ["b.rs", "a.rs", "b.rs"]);
    window.quit();

    let mut window = Window::new(&data);
    assert_eq!(frame(&mut window).mode.name, "*scratch*");
    restore(&mut window, &disk);
    assert_eq!(panes(&mut window), old);
    assert_eq!(window.message(), "");
}

#[test]
fn files_without_a_pane_come_back_too() {
    let data = data();
    let text = numbers();
    let disk = [("/a.rs", text.as_str()), ("/b.rs", text.as_str()), ("/c.rs", "c")];
    let mut window = Window::with(&data, "/a.rs", &text);
    go_to_line(&mut window, "60");
    window.open(B, "/b.rs", &text);
    go_to_line(&mut window, "80");
    let old = panes(&mut window);
    window.open(C, "/c.rs", "c");
    window.quit();

    let mut window = restored(&data, &disk);
    assert_eq!(frame(&mut window).mode.name, "c.rs");
    assert_eq!(next_file(&mut window), "b.rs");
    assert_eq!(panes(&mut window), old);
}

#[test]
fn a_shortened_file_shows_its_rest() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", &numbers());
    go_to_line(&mut window, "80");
    window.quit();
    let mut window = restored(&data, &[("/a.rs", "one\ntwo\nthree\nfour")]);
    let shown = panes(&mut window);
    assert_eq!((shown[0].2, shown[0].3), (0, Place { line: 3, column: 4 }));
}

/// The rows of a long line belong to its text, so the first one can be in the middle of a line.
#[test]
fn prose_returns_to_the_same_row() {
    let data = data();
    let text = "Some words in a long line. ".repeat(400);
    let mut window = Window::with(&data, "/notes.md", &text);
    window.press("M->");
    let old = panes(&mut window);
    assert!(old[0].2 > 10, "{old:?}");
    window.quit();
    assert_eq!(panes(&mut restored(&data, &[("/notes.md", &text)])), old);
}

#[test]
fn a_file_that_no_longer_exists_loses_its_pane() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "a");
    window.press("C-x 3 C-x o");
    window.open(B, "/b.rs", "b");
    window.press("C-x 2 C-x o");
    window.open(C, "/c.rs", "c");
    window.quit();

    let mut window = restored(&data, &[("/a.rs", "a")]);
    assert_eq!(window.message(), "b.rs and c.rs no longer exist");
    let shown = panes(&mut window);
    assert_eq!(shown.len(), 1);
    assert_eq!((shown[0].0.as_str(), shown[0].1.cells), ("a.rs", CELLS));
    let closed = window.session.calls.iter().filter(|own| matches!(own.call, Call::Close { .. }));
    assert_eq!(closed.count(), 2);
}

#[test]
fn a_file_that_does_not_open_is_reported() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "a");
    window.open(B, "/b.rs", "b");
    window.quit();

    let mut window = Window::new(&data);
    ask(&mut window);
    for request in take(&mut window.session.calls) {
        match &request.call {
            Call::Open { path } if path == "/b.rs" => {
                window.reply(request.id, Err(Problem::NotText));
            }
            _ => answer(&mut window, request, &[("/a.rs", "a")]),
        }
    }
    assert_eq!(frame(&mut window).mode.name, "a.rs");
    assert_eq!(window.message(), "b.rs: The file is not UTF-8 text");
}

#[test]
fn a_window_without_a_file_keeps_the_last_session() {
    let data = data();
    let mut window = Window::new(&data);
    ask(&mut window);
    assert_eq!(window.message(), "No files from an earlier session");
    assert_eq!(window.session.calls, []);
    window.quit();

    Window::with(&data, "/a.rs", "a").quit();
    Window::new(&data).quit();
    let mut window = restored(&data, &[("/a.rs", "a")]);
    assert_eq!(frame(&mut window).mode.name, "a.rs");
}

/// The open file stays open, and moves to its pane.
#[test]
fn the_session_before_this_one_comes_back_after_other_files() {
    let data = data();
    let text = numbers();
    let mut window = Window::with(&data, "/a.rs", &text);
    window.open(B, "/b.rs", &text);
    go_to_line(&mut window, "40");
    window.quit();

    let mut window = Window::with(&data, "/b.rs", &text);
    window.open(C, "/c.rs", "c");
    restore(&mut window, &[("/a.rs", &text)]);
    assert_eq!(frame(&mut window).mode.name, "b.rs");
    assert_eq!(cursor(&window), Place { line: 39, column: 0 });
    assert_eq!(next_file(&mut window), "a.rs");
}

#[test]
fn a_crash_loses_neither_the_panes_nor_the_unsaved_text() {
    let data = data();
    let text = numbers();
    let mut window = Window::with(&data, "/a.rs", &text);
    window.open(B, "/b.rs", &text);
    window.press("C-x 2");
    go_to_line(&mut window, "30");
    window.write("new");
    // Another window gets the focus.
    window.session.editor.set_focus(false);
    window.follow();
    drop(window);

    let mut window = Window::new(&data);
    assert!(window.message().starts_with("b.rs has unsaved changes"), "{}", window.message());
    restore(&mut window, &[("/a.rs", &text), ("/b.rs", &text)]);
    let message = "Recovered the unsaved changes of b.rs. M-x revert-file discards them";
    assert_eq!(window.message(), message);
    assert_eq!(cursor(&window), Place { line: 29, column: 3 });
    assert_eq!(panes(&mut window).len(), 2);
}

#[test]
fn unsaved_text_keeps_a_missing_file_open() {
    let data = data();
    let mut window = Window::with(&data, "/new.rs", "");
    window.write("text");
    drop(window);
    let mut window = restored(&data, &[]);
    assert_eq!((frame(&mut window).mode.name.as_str(), window.text()), ("new.rs", "text".into()));
    assert!(!window.message().contains("exist"), "{}", window.message());
}

#[test]
fn a_cancel_closes_the_files_that_have_opened() {
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "a");
    window.open(B, "/b.rs", "b");
    window.quit();

    let mut window = Window::new(&data);
    ask(&mut window);
    let mut calls = take(&mut window.session.calls).into_iter();
    answer(&mut window, calls.next().unwrap(), &[("/a.rs", "a")]);
    window.press("C-g");
    let is_close = |own: &Request| matches!(own.call, Call::Close { .. });
    assert_eq!(window.session.calls.iter().filter(|own| is_close(own)).count(), 1);
    for call in calls {
        answer(&mut window, call, &[("/b.rs", "b")]);
    }
    assert_eq!(window.session.calls.iter().filter(|own| is_close(own)).count(), 2);
    assert_eq!(frame(&mut window).mode.name, "*scratch*");
    window.press("C-x b");
    assert_eq!(window.message(), "No other file is open");
    // The command works again, and the canceled one has not changed the stored session.
    restore(&mut window, &[("/a.rs", "a"), ("/b.rs", "b")]);
    assert_eq!(frame(&mut window).mode.name, "b.rs");
}

#[test]
fn keys_wait_for_the_files_and_a_prompt_comes_first() {
    let data = data();
    Window::with(&data, "/a.rs", "a").quit();
    let mut window = Window::new(&data);
    ask(&mut window);
    let calls = take(&mut window.session.calls);
    window.write("x");
    for call in calls {
        answer(&mut window, call, &[("/a.rs", "a")]);
    }
    assert_eq!(window.text(), "xa");
    drop(window);

    let mut window = Window::new(&data);
    window.press("M-x");
    window.write("restore-session");
    window.press("RET M-x");
    window.hear();
    for call in take(&mut window.session.calls) {
        answer(&mut window, call, &[("/a.rs", "a")]);
    }
    assert_eq!(frame(&mut window).mode.name, "*scratch*");
    window.press("C-g");
    assert_eq!(frame(&mut window).mode.name, "a.rs");
}

#[test]
fn the_end_of_the_host_ends_the_wait() {
    let data = data();
    Window::with(&data, "/a.rs", "a").quit();
    let mut window = Window::new(&data);
    ask(&mut window);
    window.session.editor.disconnect("The host process exited", Duration::ZERO);
    window.write("x");
    assert_eq!((frame(&mut window).mode.name.as_str(), window.text()), ("*scratch*", "x".into()));
}

/// The lines of a folder change between two sessions.
#[test]
fn a_listed_folder_returns_to_the_same_item() {
    let data = data();
    let mut window = Window::new(&data);
    let effects = window.session.editor.open("/work");
    window.session.take(effects);
    let id = window.session.last(|call| matches!(call, Call::Open { .. }));
    window.reply(id, Ok(listed("/work", vec![file("b.rs", 1, 1), file("c.rs", 1, 1)])));
    window.press("C-n");
    let item = |window: &Window| {
        let place = cursor(window);
        window.text().lines().nth(place.line).unwrap().to_owned()
    };
    assert_eq!(item(&window), "c.rs");
    window.quit();

    let mut window = Window::new(&data);
    ask(&mut window);
    for request in take(&mut window.session.calls) {
        let names = ["a.rs", "b.rs", "c.rs"];
        let items = names.map(|name| file(name, 1, 1)).to_vec();
        match request.call {
            Call::Open { .. } => window.reply(request.id, Ok(listed("/work", items))),
            _ => answer(&mut window, request, &[]),
        }
    }
    assert_eq!(item(&window), "c.rs");
    assert!(frame(&mut window).is_listing);
}

/// The terminal cannot come back, and an open one stays below the panes.
#[test]
fn the_terminal_is_not_a_part_of_the_session() {
    let open_shell = |window: &mut Window| {
        window.press("C-x t");
        let id = window.session.last(|call| matches!(call, Call::StartTerminal { .. }));
        window.reply(id, Ok(Answer::Terminal { terminal: TerminalId(0) }));
    };
    let data = data();
    let mut window = Window::with(&data, "/a.rs", "a");
    window.press("C-x 2");
    open_shell(&mut window);
    assert_eq!(panes(&mut window).len(), 2);
    drop(window);

    let mut window = Window::new(&data);
    open_shell(&mut window);
    assert!(frame(&mut window).terminal.is_some_and(|pane| pane.is_active));
    ask(&mut window);
    for request in take(&mut window.session.calls) {
        answer(&mut window, request, &[("/a.rs", "a")]);
    }
    let shown = frame(&mut window);
    assert!(shown.terminal.is_some_and(|pane| !pane.is_active));
    assert!(shown.layout.has_tool_below());
    assert_eq!((shown.mode.name.as_str(), shown.others.len()), ("a.rs", 1));
}
