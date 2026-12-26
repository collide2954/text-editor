//! Tests against a made-up kernel, which is this program itself.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::env;
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

use text_editor_interface::Program;
use wasm_plugin_studio::kernel::{End, Form, Output, Shown, Stop, Told};

use shared::made_up;
use shared::session::Session;

#[test]
#[ignore = "this is the kernel of the other tests"]
fn plays_a_kernel() {
    made_up::play();
}

/// Starts the made-up kernel. A mode is a word such as `stubborn`.
fn launch(mode: &str) -> Program {
    let name = env::current_exe().unwrap().display().to_string();
    let words = ["--ignored", "--exact", "plays_a_kernel", "--nocapture", mode];
    let arguments = words.map(str::to_owned).to_vec();
    Program { name, arguments, folder: ".".into() }
}

fn text(text: &str) -> Output {
    Output::Text { text: text.into(), is_error: false, lost: 0 }
}

fn value(text: &str) -> Output {
    Output::Shown(Shown { text: text.into(), form: Form::Text })
}

fn only_value(outputs: &[Output]) -> String {
    match outputs {
        [Output::Shown(Shown { text, .. })] => text.to_string(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn code_runs_and_its_outputs_come_back() {
    let session = Session::new(launch("plain"));
    let (outputs, end) = session.run(7, "print a\nprint b\nvalue 42");
    assert_eq!((outputs, end), (vec![text("a\nb\n"), value("42")], End::Finished));
    // The kernel keeps what the code before did.
    assert_eq!(session.run(8, "count").0, [value("2")]);
}

#[test]
fn a_kernel_tells_what_happens_in_order() {
    let session = Session::new(launch("plain"));
    session.kernel().run(1, "print a");
    assert_eq!(session.next(), Told::Ready { language: "python 3.99".into() });
    assert_eq!(session.next(), Told::Started(1));
    assert_eq!(session.next(), Told::Outputs(1, vec![text("a\n")]));
    assert!(matches!(session.next(), Told::Done { run: 1, end: End::Finished, .. }));
}

#[test]
fn runs_wait_for_each_other_and_keep_their_own_outputs() {
    let session = Session::new(launch("plain"));
    for number in 1..=5 {
        session.kernel().run(number, &format!("print {number}\nsleep 5\nprint end"));
    }
    for number in 1..=5 {
        assert_eq!(session.done(number), (vec![text(&format!("{number}\nend\n"))], End::Finished));
    }
}

#[test]
fn an_error_stops_the_runs_that_wait() {
    let session = Session::new(launch("plain"));
    session.kernel().run(1, "print a\nfail Oops\nprint never");
    session.kernel().run(2, "print never");
    session.kernel().run(3, "print never");
    let (outputs, end) = session.done(1);
    assert_eq!(end, End::Failed);
    let [printed, Output::Fault(fault)] = &outputs[..] else { panic!("{outputs:?}") };
    assert_eq!((printed, fault.name.as_str()), (&text("a\n"), "Oops"));
    assert_eq!(session.done(2), (vec![], End::Skipped));
    assert_eq!(session.done(3), (vec![], End::Skipped));
    // A run that is asked for afterwards is new.
    assert_eq!(session.run(4, "print b"), (vec![text("b\n")], End::Finished));
}

#[test]
fn a_run_is_interrupted() {
    let session = Session::new(launch("plain"));
    session.kernel().run(1, "print a\nforever");
    session.printed(1);
    session.kernel().interrupt();
    let (_, end) = session.done(1);
    assert_eq!(end, End::Failed);
    assert_eq!(session.run(2, "print b").0, [text("b\n")]);
}

#[test]
fn an_interrupt_waits_for_the_start_of_the_code() {
    let session = Session::new(launch("slow"));
    assert_eq!(session.run(1, "print a").0, [text("a\n")]);
    session.kernel().run(2, "forever");
    session.kernel().interrupt();
    assert_eq!(session.done(2).1, End::Failed);
}

#[test]
fn an_interrupt_without_a_run_does_nothing() {
    let session = Session::new(launch("plain"));
    assert_eq!(session.run(1, "print a").0, [text("a\n")]);
    session.kernel().interrupt();
    assert_eq!(session.run(2, "print b").0, [text("b\n")]);
}

#[test]
fn a_run_that_waits_for_the_start_can_be_taken_back() {
    let session = Session::new(launch("plain"));
    session.kernel().run(1, "print never");
    session.kernel().interrupt();
    assert_eq!(session.done(1), (vec![], End::Skipped));
}

#[test]
fn a_kernel_that_dies_says_why() {
    let session = Session::new(launch("plain"));
    session.kernel().run(1, "print last words\ndie");
    session.kernel().run(2, "print never");
    assert_eq!(session.done(1), (vec![text("last words\n")], End::Lost));
    assert_eq!(session.done(2), (vec![], End::Skipped));
    assert_eq!(session.stopped(), Stop::Ended("OutOfLuck: the kernel dies".into()));
}

#[test]
fn a_python_without_ipykernel_is_known() {
    let session = Session::new(launch("missing"));
    session.kernel().run(1, "print never");
    assert_eq!(session.done(1), (vec![], End::Skipped));
    assert_eq!(session.stopped(), Stop::NoKernel);
}

#[test]
fn an_expression_has_a_value_without_a_run() {
    let session = Session::new(launch("plain"));
    let answer = |number, expression| {
        session.kernel().ask(number, expression);
        loop {
            match session.next() {
                Told::Ready { .. } => {}
                Told::Answered(answered, answer) if answered == number => return answer,
                other => panic!("{other:?}"),
            }
        }
    };
    assert!(answer(1, "names").unwrap()["ok"]["variables"].is_array());
    assert_eq!(answer(2, "nothing"), Err("NameError: nothing".into()));
    assert_eq!(session.run(3, "count").0, [value("1")]);
    session.kernel().run(4, "die");
    session.kernel().ask(5, "names");
    while !matches!(session.next(), Told::Answered(5, Err(_))) {}
}

#[test]
fn a_missing_python_is_known() {
    let session = Session::new(Program { name: "no-such-python".into(), ..launch("plain") });
    assert_eq!(session.stopped(), Stop::NoPython);
}

#[test]
fn a_run_ends_also_when_the_last_message_is_lost() {
    let session = Session::new(launch("forgetful"));
    assert_eq!(session.run(1, "print a"), (vec![text("a\n")], End::Finished));
}

#[test]
fn a_run_without_a_reply_fails_and_says_so() {
    let session = Session::new(launch("mute"));
    session.kernel().run(1, "print a");
    session.kernel().run(2, "print never");
    let (outputs, end) = session.done(1);
    let [printed, Output::Fault(fault)] = &outputs[..] else { panic!("{outputs:?}") };
    assert_eq!((printed, end), (&text("a\n"), End::Failed));
    assert_eq!(fault.value, "The kernel did not send the result of this code");
    assert_eq!(session.done(2), (vec![], End::Skipped));
    // An error is a result.
    let (outputs, end) = session.run(3, "fail Oops");
    assert_eq!((outputs.len(), end), (1, End::Failed));
}

#[test]
fn an_error_that_only_the_reply_contains_is_shown() {
    let session = Session::new(launch("silent"));
    let (outputs, end) = session.run(1, "fail Oops");
    let [Output::Fault(fault)] = &outputs[..] else { panic!("{outputs:?}") };
    assert_eq!((&*fault.name, &*fault.value, end), ("Oops", "from the reply", End::Failed));
}

#[test]
fn a_connection_that_breaks_at_the_start_is_made_again() {
    let session = Session::new(launch("shy"));
    assert_eq!(session.run(1, "print a").0, [text("a\n")]);
}

#[test]
fn a_message_with_a_wrong_signature_is_not_heard() {
    let session = Session::new(launch("forged"));
    assert_eq!(session.run(1, "print a").0, [text("a\n")]);
}

#[test]
fn much_text_does_not_send_a_message_for_each_line() {
    let session = Session::new(launch("plain"));
    session.kernel().run(1, "flood 3000");
    let (mut count, mut last) = (0, Vec::new());
    loop {
        match session.next() {
            Told::Outputs(_, outputs) => (count, last) = (count + 1, outputs),
            Told::Done { time, .. } => {
                let most = time.as_millis() / 50 + 2;
                assert!(count <= most, "{count} in {time:?}");
                break;
            }
            _ => {}
        }
    }
    let [Output::Text { text, .. }] = &last[..] else { panic!("{last:?}") };
    assert_eq!(text.lines().count(), 3000);
}

#[test]
fn a_kernel_gets_its_folder() {
    let folder = tempfile::tempdir().unwrap();
    let place = folder.path().display().to_string();
    let session = Session::new(Program { folder: place, ..launch("plain") });
    // One folder can have several names.
    let own = Path::new(&only_value(&session.run(1, "folder").0)).canonicalize();
    assert_eq!(own.unwrap(), folder.path().canonicalize().unwrap());
}

#[test]
fn a_kernel_ends_with_its_client() {
    for mode in ["plain", "stubborn"] {
        let mut session = Session::new(launch(mode));
        let port: u16 = only_value(&session.run(1, "port").0).parse().unwrap();
        assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
        let start = Instant::now();
        session.close();
        assert!(start.elapsed() < Duration::from_secs(20));
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "{mode}");
        assert_eq!(session.told.recv(), Ok(Told::Stopped(Stop::Closed)));
    }
}
