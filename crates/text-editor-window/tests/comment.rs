#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Call, Event, FileId, Language};

const FILE: FileId = FileId(0);

fn with_sign(text: &str, comment: Option<&str>) -> Session {
    let mut session = Session::with(text);
    let language =
        Language { name: "A".into(), comment: comment.map(Into::into), ..Language::default() };
    session.editor.hear(Event::Language { file: FILE, language: Some(language) });
    session
}

#[test]
fn a_line_becomes_a_comment_with_the_sign_of_its_plugin() {
    for sign in ["//", "#"] {
        let mut session = with_sign("a\n\tb\n", Some(sign));
        session.press("C-n M-;");
        assert_eq!(session.text(), format!("a\n\t{sign} b\n"));
        assert!(matches!(session.calls.last().unwrap().call, Call::Edit { file: FILE, .. }));
        session.press("M-;");
        assert_eq!(session.text(), "a\n\tb\n");
    }
}

#[test]
fn marked_lines_become_comments_and_the_next_move_ends_the_mark() {
    let mut session = with_sign("a\nb\nc\n", Some("//"));
    session.press("C-SPC C-n C-n M-;");
    assert_eq!(session.text(), "// a\n// b\nc\n");
    session.press("M-;");
    assert_eq!(session.text(), "a\nb\nc\n");
    session.press("C-n");
    assert!(session.editor.document().selections().primary().is_empty());
}

#[test]
fn a_file_without_a_sign_says_why_nothing_happens() {
    let message = "No plugin defines a line comment prefix for this file";
    let mut session = with_sign("a", None);
    session.press("M-;");
    assert_eq!((session.text().as_str(), session.editor.message()), ("a", message));
    let mut session = Session::with("a");
    session.press("M-;");
    assert_eq!((session.text().as_str(), session.editor.message()), ("a", message));
}
