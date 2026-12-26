//! The completion of a path in a prompt, against a list of calls in place of a host.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use session::listing::{folder, item, listed};
use text_editor_protocol::{Answer, Call, FileId, Item, ItemKind, Problem};

fn file(name: &str) -> Item {
    item(name, ItemKind::File, 5, 1)
}

fn items() -> Vec<Item> {
    let link = ItemKind::Link { target: "src".into(), is_folder: true };
    vec![
        file("main.rs"),
        file("main_test.rs"),
        file("README.md"),
        file(".gitignore"),
        file("b\nc"),
        folder("src"),
        folder("static"),
        folder("target"),
        Item { kind: link, ..file("linked") },
    ]
}

/// A session with a file in `/home/work`.
fn opened() -> Session {
    let mut session = Session::new();
    session.open(FileId(0), "/home/work/main.rs", "text");
    session
}

/// The prompt of a command, with the names in `/home/work`.
fn asking(command: &str) -> Session {
    let mut session = opened();
    session.press("M-x");
    session.write(command);
    session.press("RET");
    tell(&mut session, "/home/work/", items());
    session
}

/// Gives the last request for a folder its answer.
fn tell(session: &mut Session, path: &str, items: Vec<Item>) {
    let call = session.last(|call| matches!(call, Call::List { .. }));
    let sent = session.calls.iter().find(|sent| sent.id == call).unwrap();
    assert_eq!(sent.call, Call::List { path: path.into() });
    session.reply(call, Ok(listed(path.trim_end_matches('/'), items)));
}

fn input(session: &Session) -> &str {
    &session.editor.prompt().unwrap().input
}

/// Returns the gray text behind the input.
fn hint(session: &mut Session) -> Option<String> {
    session.editor.screen(20, 60).hint.map(|hint| hint.rest)
}

/// Returns the rows of the pane with the names, and the selected one.
fn pane(session: &mut Session) -> (Vec<String>, Option<usize>) {
    let pane = session.editor.screen(20, 60).documentation.unwrap();
    (pane.lines(), pane.chosen)
}

fn lists(session: &Session) -> usize {
    session.calls.iter().filter(|sent| matches!(sent.call, Call::List { .. })).count()
}

#[test]
fn tab_completes_a_path_name_by_name() {
    let mut session = asking("open-file");
    session.write("sr");
    assert_eq!(hint(&mut session).as_deref(), Some("c/"));
    session.press("TAB");
    assert_eq!(input(&session), "/home/work/src/");
    tell(&mut session, "/home/work/src/", vec![file("lib.rs")]);
    session.write("l");
    session.press("TAB");
    assert_eq!(input(&session), "/home/work/src/lib.rs");
    session.press("RET");
    let path = "/home/work/src/lib.rs".into();
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path });
    assert_eq!(lists(&session), 2);
}

#[test]
fn several_names_get_their_common_start_and_then_a_pane() {
    let mut session = asking("open-file");
    session.write("m");
    session.press("TAB");
    assert_eq!(input(&session), "/home/work/main");
    assert!(session.editor.screen(20, 60).documentation.is_none());
    session.press("TAB");
    assert_eq!(pane(&mut session), (vec!["main.rs".into(), "main_test.rs".into()], None));
    session.press("DEL DEL DEL DEL");
    let all = ["linked/", "src/", "static/", "target/", "main.rs", "main_test.rs", "README.md"];
    assert_eq!(pane(&mut session).0, all);
    session.write(".");
    assert_eq!(pane(&mut session).0, [".gitignore"]);
}

#[test]
fn return_uses_only_the_input() {
    let mut session = asking("open-file");
    assert_eq!(hint(&mut session), None);
    session.write("main");
    assert_eq!(hint(&mut session).as_deref(), Some(".rs"));
    session.press("RET");
    let path = "/home/work/main".into();
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path });
}

#[test]
fn a_selected_name_is_in_the_input() {
    let mut session = asking("open-file");
    session.write("s");
    session.press("C-n");
    assert_eq!(input(&session), "/home/work/src/");
    assert_eq!(hint(&mut session).as_deref(), Some(""));
    session.press("C-n");
    assert_eq!(input(&session), "/home/work/static/");
    session.press("C-n C-p");
    assert_eq!(input(&session), "/home/work/static/");
    // The names of the folder are requested only when the user continues in it.
    assert_eq!(lists(&session), 1);
    session.press("TAB");
    tell(&mut session, "/home/work/static/", vec![file("a.css")]);
    session.press("TAB");
    assert_eq!(input(&session), "/home/work/static/a.css");

    let mut session = asking("open-file");
    session.write("ma");
    session.press("C-p");
    assert_eq!(input(&session), "/home/work/main_test.rs");
    session.press("RET");
    let path = "/home/work/main_test.rs".into();
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path });
}

#[test]
fn the_case_is_ignored_if_nothing_else_matches() {
    let mut session = asking("open-file");
    session.write("read");
    assert_eq!(hint(&mut session).as_deref(), Some(" \u{2192} README.md"));
    session.press("TAB");
    assert_eq!(input(&session), "/home/work/README.md");
}

#[test]
fn a_prompt_for_a_folder_offers_only_folders() {
    for command in ["dired", "trust-folder"] {
        let mut session = asking(command);
        session.write("t");
        session.press("TAB");
        assert_eq!(input(&session), "/home/work/target/");
        session.press("M-DEL");
        session.write("m");
        session.press("TAB");
        assert_eq!(input(&session), "/home/work/m");
    }
}

#[test]
fn a_tab_before_the_names_waits_for_them() {
    let mut session = opened();
    session.press("C-x C-f");
    session.write("ta");
    session.press("TAB");
    assert_eq!(input(&session), "/home/work/ta");
    tell(&mut session, "/home/work/", items());
    assert_eq!(input(&session), "/home/work/target/");

    // Another key cancels it.
    let mut session = opened();
    session.press("C-x C-f");
    session.write("ta");
    session.press("TAB x DEL");
    tell(&mut session, "/home/work/", items());
    assert_eq!(input(&session), "/home/work/ta");
}

#[test]
fn an_old_response_and_a_folder_that_is_not_there_change_nothing() {
    let mut session = asking("open-file");
    session.write("new/");
    let old = session.last(|call| *call == Call::List { path: "/home/work/new/".into() });
    session.write("a/");
    session.reply(old, Ok(listed("/home/work/new", vec![file("a.rs")])));
    session.press("TAB");
    let last = session.last(|call| *call == Call::List { path: "/home/work/new/a/".into() });
    session.reply(last, Err(Problem::System("No such folder".into())));
    assert_eq!(input(&session), "/home/work/new/a/");
    assert_eq!(session.editor.message(), "");
    session.press("C-g");
    assert!(session.editor.prompt().is_none());
}

#[test]
fn a_path_can_start_at_the_home_folder_or_at_the_root() {
    let mut session = asking("open-file");
    session.write("~");
    assert_eq!(lists(&session), 1);
    session.write("/");
    tell(&mut session, "~/", vec![folder("notes")]);
    session.write("n");
    session.press("TAB");
    assert_eq!(input(&session), "/home/work/~/notes/");
    session.write("/");
    tell(&mut session, "/", vec![folder("usr")]);
}

#[test]
fn a_prompt_in_scratch_completes_in_the_current_folder() {
    let mut session = Session::new();
    session.press("C-x C-f");
    session.answer(Ok(listed("/home/work", items())));
    assert_eq!(input(&session), "/home/work/");
    session.write("ta");
    session.press("TAB");
    assert_eq!(input(&session), "/home/work/target/");
    assert_eq!(lists(&session), 2);
}

#[test]
fn a_windows_path_keeps_its_separators() {
    let mut session = Session::new();
    session.open(FileId(0), r"C:\work\main.rs", "text");
    session.press("C-x C-f");
    let call = session.last(|call| *call == Call::List { path: r"C:\work\".into() });
    session.reply(call, Ok(listed(r"C:\work", vec![folder("src")])));
    session.write("s");
    session.press("TAB");
    assert_eq!(input(&session), r"C:\work\src\");
}

#[test]
fn the_destination_of_a_copy_is_completed() {
    let mut session = Session::new();
    session.press("C-x C-j");
    session.answer(Ok(listed("/home/work", items())));
    session.press("n C");
    tell(&mut session, "/home/work/", items());
    session.write("ta");
    session.press("TAB RET");
    let plan = session.last(|call| matches!(call, Call::Plan { .. }));
    let plan = session.calls.iter().find(|sent| sent.id == plan).unwrap();
    assert!(format!("{:?}", plan.call).contains("\"/home/work/target/\""), "{:?}", plan.call);
}

#[test]
fn an_answer_that_is_no_folder_is_ignored() {
    let mut session = opened();
    session.press("C-x C-f");
    session.answer(Ok(Answer::Lacking(Vec::new())));
    session.press("TAB");
    assert_eq!(input(&session), "/home/work/");
}
