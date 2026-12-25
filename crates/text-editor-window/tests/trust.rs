#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Call, Event, Project};

fn project(folder: &str) -> Project {
    Project { folder: folder.into(), has_subfolders: true }
}

fn asks(project: Project) -> Event {
    Event::AsksTrust { project, program: "rust-analyzer".into() }
}

fn hear(session: &mut Session, event: Event) {
    let effects = session.editor.hear(event);
    session.take(effects);
}

/// The calls since the last look.
fn calls(session: &mut Session) -> Vec<Call> {
    std::mem::take(&mut session.calls).into_iter().map(|request| request.call).collect()
}

fn bottom(session: &mut Session) -> String {
    session.editor.screen(20, 100).bottom
}

#[test]
fn a_project_is_trusted_only_after_a_yes() {
    let mut session = Session::with("");
    for _ in 0..2 {
        hear(&mut session, asks(project("/home/a/work")));
    }
    assert_eq!(bottom(&mut session), "Trust the project work? C-c y for yes, C-c n for no");
    session.press("y RET");
    assert!(calls(&mut session).iter().all(|call| !matches!(call, Call::Trust { .. })));
    assert!(bottom(&mut session).starts_with("Trust the project work?"));
    session.press("C-c y");
    assert_eq!(calls(&mut session), [Call::Trust { project: project("/home/a/work") }]);
    session.press("C-c y");
    assert_eq!(calls(&mut session), []);
}

#[test]
fn a_no_to_a_project_holds_until_the_editor_quits() {
    let mut session = Session::with("");
    hear(&mut session, asks(project("/home/a/work")));
    bottom(&mut session);
    session.press("C-c n");
    assert_eq!(session.editor.message(), "The folder work is not trusted");
    session.press("x");
    hear(&mut session, asks(project("/home/a/work")));
    assert_eq!(bottom(&mut session), "");
    hear(&mut session, asks(project("/home/a/other")));
    assert!(bottom(&mut session).starts_with("Trust the project other?"));
}

#[test]
fn the_question_names_the_folder_of_a_loose_file() {
    for (folder, name) in [("/home/a", "a"), ("C:\\files", "files"), ("/", "/")] {
        let mut session = Session::with("");
        hear(&mut session, asks(Project { folder: folder.into(), has_subfolders: false }));
        let question = format!("Trust the files in {name}? C-c y for yes, C-c n for no");
        assert_eq!(bottom(&mut session), question);
    }
}
