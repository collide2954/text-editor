#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, Event, Fault, FileId, Problem, Signature};

const FILE: FileId = FileId(0);

fn signature(label: &str, parameter: &str) -> Answer {
    let start = label.chars().count() - label[label.find(parameter).unwrap()..].chars().count();
    let parameter = start..start + parameter.chars().count();
    Answer::Signature(Some(Signature { label: label.into(), parameter }))
}

/// Returns the minibuffer with its emphasized part.
fn bottom(session: &mut Session) -> (String, String) {
    let screen = session.editor.screen(20, 60);
    let strong = screen.bottom[screen.bottom_strong].to_owned();
    (screen.bottom, strong)
}

fn shown(line: &str, strong: &str) -> (String, String) {
    (line.into(), strong.into())
}

/// Returns the positions of the requests for a signature since the last call.
fn asked(session: &mut Session) -> Vec<usize> {
    let calls = std::mem::take(&mut session.calls).into_iter();
    let position = |call| match call {
        Call::Signature { file: FILE, position } => Some(position),
        _ => None,
    };
    calls.filter_map(|request| position(request.call)).collect()
}

fn answer(session: &mut Session, result: Result<Answer, Problem>) {
    let call = session.last(|call| matches!(call, Call::Signature { .. }));
    session.reply(call, result);
}

fn rest(session: &mut Session) {
    if let Some(here) = session.editor.resting() {
        let effects = session.editor.describe(here);
        session.take(effects);
    }
}

const LABEL: &str = "fn é(a: u8, b: u8)";

#[test]
fn the_signature_follows_the_argument_that_the_user_types() {
    let mut session = Session::with("");
    session.write("f(");
    answer(&mut session, Ok(signature(LABEL, "a: u8")));
    assert_eq!(asked(&mut session), [2]);
    assert_eq!(bottom(&mut session), shown(LABEL, "a: u8"));
    session.write("1");
    assert_eq!(bottom(&mut session), shown(LABEL, "a: u8"));
    assert_eq!(asked(&mut session), [] as [usize; 0]);
    session.write(",");
    // The signature stays, but its old parameter is no longer the current one.
    assert_eq!(bottom(&mut session), shown(LABEL, ""));
    answer(&mut session, Ok(signature(LABEL, "b: u8")));
    assert_eq!(asked(&mut session), [4]);
    assert_eq!(bottom(&mut session), shown(LABEL, "b: u8"));
    session.write("2) + 1");
    assert_eq!(bottom(&mut session).0, "");
}

#[test]
fn a_signature_waits_for_the_text_that_the_user_types_on() {
    let mut session = Session::with("");
    session.write("f(");
    let first = session.last(|call| matches!(call, Call::Signature { .. }));
    session.write("ab");
    assert_eq!(asked(&mut session), [2]);
    session.reply(first, Err(Problem::Outdated));
    answer(&mut session, Ok(signature(LABEL, "a: u8")));
    assert_eq!(asked(&mut session), [4]);
    assert_eq!(bottom(&mut session), shown(LABEL, "a: u8"));
    // An answer for another call is not shown.
    session.write(", g(");
    let other = session.last(|call| matches!(call, Call::Signature { .. }));
    session.write("));");
    session.reply(other, Ok(signature("fn g()", "g")));
    assert_eq!(bottom(&mut session).0, "");
}

#[test]
fn a_cursor_that_rests_in_a_call_shows_its_signature() {
    let mut session = Session::with("f(one, 2)");
    session.press("right right");
    rest(&mut session);
    let title = session.last(|call| matches!(call, Call::Describe { .. }));
    answer(&mut session, Ok(signature(LABEL, "a: u8")));
    assert_eq!(asked(&mut session), [2]);
    assert_eq!(bottom(&mut session), shown(LABEL, "a: u8"));
    // The type of a name under the cursor is more specific.
    let one = Answer::Description { title: "one: u8".into(), text: String::new() };
    session.reply(title, Ok(one));
    assert_eq!(bottom(&mut session), shown("one: u8", ""));
    session.press("right right right");
    assert_eq!(bottom(&mut session), shown(LABEL, "a: u8"));
    session.press("right right");
    rest(&mut session);
    answer(&mut session, Ok(Answer::Signature(None)));
    assert_eq!(asked(&mut session), [7]);
    assert_eq!(bottom(&mut session), shown("", ""));
    assert!(session.editor.resting().is_none());
}

#[test]
fn a_diagnostic_comes_first_unless_the_user_types_the_argument() {
    let mut session = Session::with("");
    session.write("f(");
    answer(&mut session, Ok(signature(LABEL, "a: u8")));
    let fault = Fault { start: 0, end: 2, is_error: true, message: "no".into() };
    session.editor.hear(Event::Faults { file: FILE, index: 0, edits: 2, faults: vec![fault] });
    assert_eq!(bottom(&mut session), shown(LABEL, "a: u8"));
    session.press("left right");
    assert_eq!(bottom(&mut session), shown("no", ""));
}

#[test]
fn a_message_or_a_prompt_hides_the_signature() {
    let mut session = Session::with("");
    session.write("f(");
    answer(&mut session, Ok(signature(LABEL, "a: u8")));
    session.press("M-x");
    assert_eq!(bottom(&mut session), shown("M-x ", ""));
    session.press("ESC C-x");
    assert_eq!(bottom(&mut session), shown("C-x-", ""));
}
