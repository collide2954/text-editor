#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{
    Action, ActionId, ActionKind, Answer, Call, FileChange, FileId, Problem,
};
use text_editor_text::{Change, Edit};
use text_editor_window::{DiffKind, Pane, Row};

const A: FileId = FileId(0);
const B: FileId = FileId(1);

fn action(entry: usize, title: &str, kind: ActionKind) -> Action {
    Action { id: ActionId { server: 1, list: 7, entry }, title: title.into(), kind }
}

fn change(path: &str, text: &str) -> FileChange {
    FileChange { path: path.into(), change: Change::new(vec![Edit::new(0..0, text)]).unwrap() }
}

/// A session with the list of actions for the cursor.
fn with_actions() -> Session {
    let mut session = Session::with("one two");
    session.press("C-c a");
    let actions = vec![
        action(0, "Import `HashMap`", ActionKind::Fix),
        action(1, "Import `BTreeMap`", ActionKind::Fix),
        action(2, "Extract into function", ActionKind::Extract),
    ];
    session.answer(Ok(Answer::Actions(actions)));
    session
}

fn offers(session: &Session) -> Vec<String> {
    session.editor.offers().into_iter().map(|(name, _)| name).collect()
}

#[test]
fn the_actions_are_for_the_cursor_or_the_selection() {
    let mut session = Session::with("one two");
    session.press("M-f C-c a");
    assert_eq!(session.calls[0].call, Call::Actions { file: A, range: 3..3 });
    session.answer(Ok(Answer::Actions(Vec::new())));
    assert_eq!(session.editor.message(), "No code actions here");
    session.press("C-SPC M-b C-c a");
    assert_eq!(session.calls[1].call, Call::Actions { file: A, range: 0..3 });
    session.answer(Err(Problem::NoServer));
    assert!(session.editor.prompt().is_none());
    assert_ne!(session.editor.message(), "");
}

#[test]
fn the_list_opens_at_once_and_an_input_filters_it() {
    let mut session = with_actions();
    let screen = session.editor.screen(20, 60);
    let pane = screen.documentation.unwrap();
    let rows: Vec<_> = pane.rows.iter().map(Row::text).collect();
    assert_eq!(rows, ["Import `HashMap`", "Import `BTreeMap`", "Extract into function"]);
    assert_eq!(pane.details, ["fix", "fix", "extract"]);
    assert_eq!(pane.chosen, Some(0));
    session.write("map imp");
    assert_eq!(offers(&session), ["Import `HashMap`", "Import `BTreeMap`"]);
    session.press("C-n RET");
    let id = action(1, "", ActionKind::Fix).id;
    assert_eq!(session.calls.last().unwrap().call, Call::Act { file: A, action: id });
    assert!(matches!(session.editor.screen(20, 60).leaving, Some(Pane::Documentation(_))));
}

#[test]
fn an_action_changes_the_file_and_one_undo_takes_it_back() {
    let mut session = with_actions();
    session.press("RET");
    session.answer(Ok(Answer::Changes(vec![change("/a.rs", "use a;\n")])));
    assert_eq!(session.text(), "use a;\none two");
    assert_eq!(session.editor.message(), "Applied: Import `HashMap`");
    session.press("C-z");
    assert_eq!(session.text(), "one two");
}

#[test]
fn an_action_can_change_a_file_that_is_not_open() {
    let mut session = with_actions();
    session.write("extract");
    session.press("RET");
    let changes = vec![change("/a.rs", "x"), change("/b.rs", "y")];
    session.answer(Ok(Answer::Changes(changes)));
    let open = session.last(|call| *call == Call::Open { path: "/b.rs".into() });
    session.reply(open, Ok(Answer::Opened { file: B, path: "/b.rs".into(), text: "b".into() }));
    assert_eq!(session.editor.message(), "Applied in 2 files: Extract into function");
    assert_eq!(session.text(), "xone two");
    session.press("C-x b RET");
    assert_eq!(session.text(), "yb");
}

/// Returns the number of requests for the changes of an action.
fn acts(session: &Session) -> usize {
    session.calls.iter().filter(|sent| matches!(sent.call, Call::Act { .. })).count()
}

/// Returns the diff below the list, with a sign for each kind of line.
fn preview(session: &mut Session, rows: usize) -> Vec<String> {
    let pane = session.editor.screen(rows, 60).documentation.unwrap();
    assert!(pane.diff.is_empty() || pane.diff_row + pane.diff.len() <= pane.height);
    let line = |line: &text_editor_window::DiffLine| match line.kind {
        DiffKind::Note => line.text.clone(),
        DiffKind::Old => format!("-{}", line.text),
        DiffKind::New => format!("+{}", line.text),
    };
    pane.diff.iter().map(line).collect()
}

#[test]
fn the_list_shows_what_the_selected_action_changes() {
    let mut session = with_actions();
    assert_eq!(preview(&mut session, 40), Vec::<String>::new());
    session.answer(Ok(Answer::Changes(vec![change("/a.rs", "use a;\n")])));
    assert_eq!(preview(&mut session, 40), ["a.rs:1", "+use a;"]);
    assert_eq!(session.text(), "one two");

    session.press("C-n");
    assert_eq!(preview(&mut session, 40), Vec::<String>::new());
    let changes = vec![change("/b.rs", "x"), change("/a.rs", "\t")];
    session.answer(Ok(Answer::Changes(changes)));
    let both = ["a.rs:1", "-one two", "+    one two", "/b.rs, 1 change"];
    assert_eq!(preview(&mut session, 40), both);

    // The changes of an earlier selection need no other request, not even to apply them.
    session.press("C-p");
    assert_eq!(preview(&mut session, 40), ["a.rs:1", "+use a;"]);
    session.press("RET");
    assert_eq!(acts(&session), 2);
    assert_eq!(session.text(), "use a;\none two");
    assert_eq!(session.editor.message(), "Applied: Import `HashMap`");
}

#[test]
fn a_failed_preview_shows_the_reason() {
    let mut session = with_actions();
    session.answer(Err(Problem::Outdated));
    assert_eq!(preview(&mut session, 40).len(), 1);
    session.press("RET");
    assert_eq!(acts(&session), 2);
}

#[test]
fn a_long_preview_ends_with_the_number_of_the_other_lines() {
    let mut session = with_actions();
    session.answer(Ok(Answer::Changes(vec![change("/a.rs", &"line\n".repeat(99))])));
    let lines = preview(&mut session, 40);
    let hidden = 100 - (lines.len() - 1);
    assert_eq!(*lines.last().unwrap(), format!("\u{2026} {hidden} more lines"));
    for rows in 1..40 {
        preview(&mut session, rows);
    }
}

#[test]
fn a_preview_does_not_outlive_its_list() {
    let mut session = with_actions();
    let act = session.last(|call| matches!(call, Call::Act { .. }));
    session.press("C-g");
    session.reply(act, Ok(Answer::Changes(vec![change("/a.rs", "x")])));
    assert_eq!(session.text(), "one two");
    assert!(session.editor.prompt().is_none());
}

#[test]
fn a_single_fix_is_applied_at_once() {
    let mut session = Session::with("one");
    session.press("C-c f");
    assert_eq!(session.calls[0].call, Call::Actions { file: A, range: 0..0 });
    let extract = action(0, "Extract", ActionKind::Extract);
    let fixes = [action(1, "Import `A`", ActionKind::Fix), action(2, "B", ActionKind::Fix)];
    session.answer(Ok(Answer::Actions(vec![fixes[0].clone(), extract.clone()])));
    assert!(session.editor.prompt().is_none());
    let id = fixes[0].id;
    assert_eq!(session.calls.last().unwrap().call, Call::Act { file: A, action: id });
    session.answer(Ok(Answer::Changes(vec![change("/a.rs", "use a;\n")])));
    assert_eq!(session.text(), "use a;\none");
    assert_eq!(session.editor.message(), "Applied: Import `A`");

    session.press("C-c f");
    session.answer(Ok(Answer::Actions(vec![extract.clone()])));
    assert_eq!(session.editor.message(), "No fix here");
    session.press("C-c f");
    session.answer(Ok(Answer::Actions([fixes.to_vec(), vec![extract]].concat())));
    assert_eq!(offers(&session), ["Import `A`", "B"]);
}

#[test]
fn only_the_last_request_opens_a_list() {
    let mut session = Session::with("one");
    session.press("C-c a");
    let first = session.last(|call| matches!(call, Call::Actions { .. }));
    session.press("C-g C-c a");
    let second = session.last(|call| matches!(call, Call::Actions { .. }));
    let answer = || Ok(Answer::Actions(vec![action(0, "A", ActionKind::Fix)]));
    session.reply(first, answer());
    assert!(session.editor.prompt().is_none());
    session.reply(second, answer());
    assert!(session.editor.prompt().is_some());
}

#[test]
fn a_late_list_or_a_wrong_input_changes_nothing() {
    let mut session = Session::with("one");
    session.press("C-c a x");
    let list = session.last(|call| matches!(call, Call::Actions { .. }));
    let actions = vec![action(0, "A", ActionKind::Fix)];
    session.reply(list, Ok(Answer::Actions(actions)));
    assert!(session.editor.prompt().is_none());

    let mut session = with_actions();
    let count = session.calls.len();
    session.write("zzz");
    session.press("RET");
    assert_eq!(session.editor.message(), "No action matches zzz");
    assert_eq!(session.calls.len(), count);
}
