#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, Event, FileId, Problem, Project, TerminalId};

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
    let id = session.last(|call| matches!(call, Call::Trust { .. }));
    assert_eq!(calls(&mut session), [Call::Trust { project: project("/home/a/work") }]);
    // A message would hide the type of the name at the cursor.
    session.reply(id, Ok(Answer::Path("/home/a/work".into())));
    assert_eq!(bottom(&mut session), "");
    session.press("C-c y");
    assert_eq!(calls(&mut session), []);
}

#[test]
fn a_no_to_a_project_holds_until_the_editor_quits() {
    let mut session = Session::with("");
    hear(&mut session, asks(project("/home/a/work")));
    bottom(&mut session);
    session.press("C-c n");
    assert_eq!(
        session.editor.message(),
        "The folder work is not trusted. Run trust-folder to trust it"
    );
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
        ("C-x v a", "Git", Call::Stage { file: FILE }),
        ("C-x v c A d d RET", "Git", commit),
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
        session.answer(not_trusted("Git"));
        assert!(bottom(&mut session).starts_with("Trust the project work?"));
        calls(&mut session);
        session.press("C-c n x C-/");
        assert!(calls(&mut session).iter().all(|call| !matches!(call, Call::Stage { .. })));
        assert_eq!(bottom(&mut session), "");
    }
}

/// The text in the pane below the file, and whether the pane has the keyboard focus.
fn pane(session: &mut Session) -> Option<(String, bool)> {
    let pane = session.editor.screen(30, 80).documentation?;
    (pane.mode.name == "*trust*").then(|| (pane.lines().join("\n"), pane.mode.is_active))
}

#[test]
fn a_pane_shows_the_whole_folder_until_the_answer() {
    for answer in ["C-c y", "C-c n"] {
        let mut session = Session::with("");
        hear(&mut session, asks(project("/home/a/work")));
        let (text, is_active) = pane(&mut session).unwrap();
        assert!(text.starts_with("/home/a/work\n"), "{text}");
        assert!(text.contains("subfolders") && text.contains("rust-analyzer"), "{text}");
        assert!(!is_active);
        session.press("x");
        assert_eq!(session.text(), "x");
        assert!(pane(&mut session).is_some());
        session.press(answer);
        assert_eq!(pane(&mut session), None);
    }
}

#[test]
fn a_closed_pane_stays_closed_and_can_be_read_again() {
    let mut session = Session::with("");
    hear(&mut session, asks(project("/home/a/work")));
    session.press("C-x o");
    assert!(pane(&mut session).unwrap().1);
    session.press("q x");
    assert_eq!(pane(&mut session), None);
    session.press("C-x b * t r u s t RET");
    assert!(pane(&mut session).unwrap().1);
    // The answer also closes the pane from inside.
    session.press("C-c n y");
    assert_eq!(pane(&mut session), None);
    assert_eq!(session.text(), "xy");
}

#[test]
fn the_pane_does_not_take_the_keys_of_the_terminal() {
    let mut session = Session::with("");
    session.press("C-x t");
    session.answer(Ok(Answer::Terminal { terminal: TerminalId(0) }));
    hear(&mut session, asks(project("/home/a/work")));
    assert_eq!(pane(&mut session), None);
    calls(&mut session);
    session.press("a");
    assert!(matches!(calls(&mut session).as_slice(), [Call::Type { .. }]));
    session.press("C-x o");
    assert!(!pane(&mut session).unwrap().1);
    session.press("C-c n");
    assert!(session.editor.screen(30, 80).terminal.is_some());
}

#[test]
fn each_project_has_its_own_question_and_pane() {
    let mut session = Session::with("");
    for name in ["one", "two"] {
        hear(&mut session, asks(project(&format!("/home/a/{name}"))));
    }
    assert!(pane(&mut session).unwrap().0.starts_with("/home/a/one\n"));
    bottom(&mut session);
    session.press("C-c n x");
    assert!(pane(&mut session).unwrap().0.starts_with("/home/a/two\n"));
    assert!(bottom(&mut session).starts_with("Trust the project two?"));
}

/// The name of a folder can be chosen to look like the text of the editor.
#[test]
fn a_name_cannot_change_the_text_of_the_question() {
    let mut session = Session::with("");
    hear(&mut session, asks(project("/home/a/work\n\u{202e}safe")));
    assert!(pane(&mut session).unwrap().0.starts_with("/home/a/work\u{fffd}\u{fffd}safe\n"));
    assert!(bottom(&mut session).starts_with("Trust the project work\u{fffd}\u{fffd}safe?"));
}

#[test]
fn a_folder_can_be_trusted_with_a_command() {
    let mut session = Session::with("");
    session.press("M-x");
    session.write("trust-folder");
    session.press("RET");
    assert_eq!(session.editor.prompt().unwrap().input, "/");
    session.write("home/a");
    session.press("RET");
    assert_eq!(calls(&mut session).last(), Some(&Call::Trust { project: project("/home/a") }));
}

#[test]
fn a_trusted_folder_answers_the_questions_about_its_projects() {
    let mut session = Session::new();
    session.open(FILE, "/home/a/work/src/a.rs", "");
    for name in ["work", "other"] {
        hear(&mut session, asks(project(&format!("/home/a/{name}"))));
        bottom(&mut session);
        session.press("C-c n x");
    }
    hear(&mut session, asks(project("/home/a/new")));
    hear(&mut session, asks(project("/home/b")));
    session.press("C-/ C-x C-s C-x v a");
    let stage = session.last(|call| matches!(call, Call::Stage { .. }));
    session.reply(stage, not_trusted("Git"));
    session.press("M-x");
    session.write("trust-folder");
    session.press("RET");
    // The prompt starts with the project of the file, and not with the folder of the file.
    assert_eq!(session.editor.prompt().unwrap().input, "/home/a/work/");
    for _ in 0.."work/".len() {
        session.press("DEL");
    }
    session.press("RET");
    assert_eq!(session.calls.last().unwrap().call, Call::Trust { project: project("/home/a/") });
    session.answer(Ok(Answer::Path("/home/a".into())));
    assert_eq!(session.editor.message(), "Trusted /home/a and its subfolders");
    assert_eq!(session.calls.last().unwrap().call, Call::Stage { file: FILE });
    session.press("C-g");
    assert!(bottom(&mut session).starts_with("Trust the project b?"));
}
