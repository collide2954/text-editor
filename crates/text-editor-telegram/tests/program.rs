//! The program itself, up to the point where it would look into the store of the system.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::process::{Command, Output, Stdio};

use text_editor_telegram_protocol::{Answer, Call, FromTelegram, Problem, Reply, Request, VERSION};

fn program(words: &[&str], input: &[u8]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_text-editor-telegram"));
    command.args(words).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn an_unknown_word_shows_how_to_use_the_program() {
    for words in [&["help"][..], &["sign-in", "+15550100199"]] {
        let output = program(words, b"");
        assert!(!output.status.success());
        assert!(String::from_utf8(output.stderr).unwrap().starts_with("Use: "));
    }
}

#[test]
fn the_program_answers_over_its_output_and_ends_with_its_input() {
    let mut input = Vec::new();
    let calls = [Call::SignOut, Call::Hello { version: VERSION + 1 }];
    for (id, call) in (1..).zip(calls) {
        text_editor_protocol::write(&mut input, &Request { id, call }).unwrap();
    }
    let output = program(&[], &input);
    assert!(output.status.success(), "{output:?}");
    let mut rest = output.stdout.as_slice();
    let results: [Result<Answer, Problem>; 2] =
        [Err(Problem::NoHello), Err(Problem::Version { program: VERSION })];
    for (id, result) in (1..).zip(results) {
        let message = text_editor_protocol::read(&mut rest).unwrap();
        assert_eq!(message, Some(FromTelegram::Reply(Reply { id, result })));
    }
    assert_eq!(rest, []);
}
