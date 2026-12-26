#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, FileId, Problem};

const TEXT: &str = "f(ab, c);\ng(de);\n";

/// Returns each selected part of the file.
fn selected(session: &Session) -> Vec<String> {
    let document = session.editor.document();
    let selections = document.selections().iter();
    selections.map(|selection| document.text().slice(selection.range())).collect()
}

fn grown(session: &mut Session) {
    let nodes = vec![vec![2..4, 1..8, 0..8, 0..9, 0..TEXT.len()]];
    session.answer(Ok(Answer::SyntaxNodes(nodes)));
}

#[test]
fn a_selection_grows_by_one_node_and_shrinks_back_to_the_cursor() {
    let mut session = Session::with(TEXT);
    session.press("right right right C-=");
    let call = Call::SyntaxNodes { file: FileId(0), positions: vec![3] };
    assert_eq!(session.calls[0].call, call);
    grown(&mut session);
    assert_eq!(selected(&session), ["ab"]);
    session.press("C-=");
    assert_eq!(selected(&session), ["(ab, c)"]);
    session.press("C-= C-= C-=");
    assert_eq!(selected(&session), [TEXT]);
    session.press("C-=");
    assert_eq!(session.editor.message(), "Nothing larger to select");
    session.press("C-- C-- C-- C--");
    assert_eq!(selected(&session), ["ab"]);
    session.press("C--");
    assert_eq!(session.editor.document().selections().primary().range(), 3..3);
    session.press("C--");
    assert_eq!(session.editor.message(), "The selection has not grown");
    // No step needed another request.
    assert_eq!(session.calls.len(), 1);
}

#[test]
fn keys_before_the_response_count() {
    let mut session = Session::with(TEXT);
    session.press("right right right C-= C-=");
    assert_eq!(session.calls.len(), 1);
    grown(&mut session);
    assert_eq!(selected(&session), ["(ab, c)"]);
}

#[test]
fn another_selection_starts_again() {
    let mut session = Session::with(TEXT);
    session.press("right right right C-=");
    grown(&mut session);
    session.press("S-left C-=");
    let call = Call::SyntaxNodes { file: FileId(0), positions: vec![1] };
    assert_eq!(session.calls[1].call, call);
    grown(&mut session);
    // The first node is smaller than this selection.
    assert_eq!(selected(&session), ["(ab, c)"]);
    session.press("x");
    assert_eq!(session.text(), "fx;\ng(de);\n");
    session.press("C--");
    assert_eq!(session.editor.message(), "The selection has not grown");
}

#[test]
fn each_cursor_grows_by_its_own_nodes() {
    let mut session = Session::with(TEXT);
    session.press("right right C-S-down C-=");
    let call = Call::SyntaxNodes { file: FileId(0), positions: vec![2, 12] };
    assert_eq!(session.calls[0].call, call);
    let nodes = vec![vec![2..4, 0..9], vec![12..14, 10..17]];
    session.answer(Ok(Answer::SyntaxNodes(nodes)));
    assert_eq!(selected(&session), ["ab", "de"]);
    session.press("C-=");
    assert_eq!(selected(&session), ["f(ab, c);", "g(de);\n"]);
    session.press("C-- C--");
    assert_eq!(selected(&session), ["", ""]);
}

#[test]
fn a_late_response_or_a_problem_selects_nothing() {
    let mut session = Session::with(TEXT);
    session.press("C-= right");
    grown(&mut session);
    assert_eq!(selected(&session), [""]);
    session.press("C-=");
    session.answer(Err(Problem::NoServer));
    assert_eq!(session.editor.message(), "No language server is ready for this file");
    session.press("C-=");
    assert_eq!(session.calls.len(), 3);
}

#[test]
fn a_large_node_does_not_scroll_the_file() {
    let text = "one\n".repeat(60);
    let mut session = Session::with(&text);
    session.editor.screen(12, 40);
    session.press("M->");
    let rows = |session: &mut Session| session.editor.screen(12, 40).rows[0].text();
    let before = (rows(&mut session), session.editor.screen(12, 40).mode.part);
    session.press("C-=");
    session.answer(Ok(Answer::SyntaxNodes(vec![vec![0..text.len()]])));
    assert_eq!(selected(&session), [text]);
    assert_eq!((rows(&mut session), session.editor.screen(12, 40).mode.part), before);
}
