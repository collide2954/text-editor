//! The keys of the table in the real window, without its process.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]
#![allow(dead_code, reason = "each test program uses a part of the session")]

mod session;

use session::{Session, TEXTS, table};

/// Runs keys that real Vim 9.1 ran too. `sample.json` has its text, cursor and unnamed register.
///
/// The sample is from the generated sequences of `compare.rs`. It leaves out the sequences with
/// another result, because Vim differs there by design or by accident:
///
/// - The editor indents and cleans a new line by its own rules.
/// - A copy of an empty text does not change the clipboard.
/// - A text object with a count that is too large does nothing, but Vim still moves the cursor.
/// - `.` puts the text again after a put over a selection, but Vim only deletes.
/// - Vim counts an operator without any change as an undo step.
/// - Lines that replace a block go below all of it, and not below its first line.
#[test]
fn the_sample_has_the_same_result_as_in_vim() {
    let table = table();
    let cases: Vec<(Start, End)> = serde_json::from_str(include_str!("sample.json")).unwrap();
    assert!(cases.len() >= 600);
    for ((text, line, column, commands), end) in cases {
        let mut session = Session::new(TEXTS[text], &table);
        session.prepare(line, column);
        for keys in &commands {
            session.press(keys);
            session.press("<ESC>");
        }
        let (line_after, column_after) = session.place();
        let mut after = session.text();
        if !after.ends_with('\n') {
            after.push('\n');
        }
        let own: End = (after, line_after, column_after, session.clipboard);
        assert_eq!(own, end, "{commands:?} at {line}:{column} of {:?}", TEXTS[text]);
    }
}

type Start = (usize, usize, usize, Vec<String>);
type End = (String, usize, usize, String);
