#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, Event, FileId, Problem, Project};

const FILE: FileId = FileId(0);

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

fn not_trusted(program: &str) -> Result<Answer, Problem> {
    Err(Problem::NotTrusted { project: project("/home/a/work"), program: program.into() })
}

#[test]
fn a_yes_to_the_project_runs_the_action_that_waited() {
    let trust = Call::Trust { project: project("/home/a/work") };
    let test = Call::Test { file: FILE, position: None };
    let commit = Call::Commit { file: FILE, message: "Add".into() };
    let cases = [
        ("C-c T", "go", test),
        ("C-x v a", "git", Call::Stage { file: FILE }),
        ("C-x v c A d d RET", "git", commit),
    ];
    for (keys, program, call) in cases {
        let mut session = Session::with("");
        session.press(keys);
        assert_eq!(session.calls.last().unwrap().call, call);
        session.answer(not_trusted(program));
        assert!(bottom(&mut session).starts_with("Trust the project work?"), "{keys}");
        calls(&mut session);
        session.press("C-c y");
        assert_eq!(calls(&mut session), [trust.clone(), call]);
    }
}

#[test]
fn a_no_to_the_project_drops_the_action_and_the_next_try_asks_again() {
    let mut session = Session::with("");
    hear(&mut session, asks(project("/home/a/work")));
    for _ in 0..2 {
        session.press("C-x v a");
        session.answer(not_trusted("git"));
        assert!(bottom(&mut session).starts_with("Trust the project work?"));
        calls(&mut session);
        session.press("C-c n x C-/");
        assert!(calls(&mut session).iter().all(|call| !matches!(call, Call::Stage { .. })));
        assert_eq!(bottom(&mut session), "");
    }
}
