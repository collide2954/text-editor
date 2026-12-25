//! Tests against a made-up kernel, which is this program itself.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod made_up;

use std::env;
use std::net::TcpStream;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use text_editor_kernel::{End, Form, Kernel, Launch, Output, Shown, Stop, Told};

/// Is long enough for a computer that does much else.
const PATIENCE: Duration = Duration::from_secs(60);

#[test]
#[ignore = "this is the kernel of the other tests"]
fn plays_a_kernel() {
    made_up::play();
}

/// Starts the made-up kernel. A mode is a word such as `stubborn`.
fn launch(mode: &str) -> Launch {
    let program = env::current_exe().unwrap().display().to_string();
    let words =
        ["--ignored", "--exact", "plays_a_kernel", "--nocapture", mode, "{connection_file}"];
    let command = std::iter::once(program).chain(words.map(str::to_owned)).collect();
    Launch { command, ..Launch::default() }
}

struct Session {
    /// Is there until the end of the test.
    kernel: Option<Kernel>,
    told: Receiver<Told>,
}

impl Session {
    fn new(launch: Launch) -> Self {
        let (sender, told) = channel();
        let kernel = Kernel::start(launch, move |event| {
            let _ = sender.send(event);
        });
        Self { kernel: Some(kernel), told }
    }

    fn kernel(&self) -> &Kernel {
        self.kernel.as_ref().unwrap()
    }

    fn close(&mut self) {
        if let Some(kernel) = self.kernel.take() {
            kernel.close();
        }
    }

    fn next(&self) -> Told {
        self.told.recv_timeout(PATIENCE).unwrap()
    }

    /// Waits for the end of a run, and returns its last outputs.
    fn done(&self, number: u64) -> (Vec<Output>, End) {
        let mut last = Vec::new();
        loop {
            match self.next() {
                Told::Outputs(run, outputs) if run == number => last = outputs,
                Told::Done { run, end, .. } if run == number => return (last, end),
                Told::Stopped(stop) => panic!("{stop:?}"),
                _ => {}
            }
        }
    }

    fn run(&self, number: u64, code: &str) -> (Vec<Output>, End) {
        self.kernel().run(number, code);
        self.done(number)
    }

    /// Waits until a run has printed something.
    fn printed(&self, number: u64) {
        loop {
            match self.next() {
                Told::Outputs(run, _) if run == number => return,
                Told::Stopped(stop) => panic!("{stop:?}"),
                _ => {}
            }
        }
    }

    fn stopped(&self) -> Stop {
        loop {
            if let Told::Stopped(stop) = self.next() {
                return stop;
            }
        }
    }
}

impl Drop for Session {
    /// Ends the kernel, and shows what it told last, so that a failed test says more.
    fn drop(&mut self) {
        self.close();
        for event in self.told.try_iter() {
            println!("{event:?}");
        }
    }
}

fn text(text: &str) -> Output {
    Output::Text { text: text.into(), is_error: false, lost: 0 }
}

fn value(text: &str) -> Output {
    Output::Shown(Shown { text: text.into(), form: Form::Text })
}

fn only_value(outputs: &[Output]) -> String {
    match outputs {
        [Output::Shown(Shown { text, .. })] => text.clone(),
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
fn a_run_is_interrupted_with_a_message() {
    let session = Session::new(Launch { takes_interrupt_message: true, ..launch("plain") });
    session.kernel().run(1, "print a\nforever");
    session.printed(1);
    session.kernel().interrupt();
    let (_, end) = session.done(1);
    assert_eq!(end, End::Failed);
    assert_eq!(session.run(2, "print b").0, [text("b\n")]);
}

#[cfg(unix)]
#[test]
fn a_run_is_interrupted_with_a_signal() {
    let session = Session::new(launch("plain"));
    session.kernel().run(1, "print a\nforever");
    session.printed(1);
    session.kernel().interrupt();
    assert_eq!(session.done(1).1, End::Failed);
    assert_eq!(session.run(2, "print b").0, [text("b\n")]);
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
fn a_program_that_is_not_there_is_named() {
    let command = vec!["no-such-python".to_owned(), "{connection_file}".to_owned()];
    let session = Session::new(Launch { command, ..Launch::default() });
    let Stop::Ended(reason) = session.stopped() else { panic!() };
    assert!(reason.starts_with("no-such-python does not run: "), "{reason}");
}

#[test]
fn a_run_ends_also_when_the_last_message_is_lost() {
    let session = Session::new(launch("forgetful"));
    assert_eq!(session.run(1, "print a"), (vec![text("a\n")], End::Finished));
}

#[test]
fn a_connection_that_breaks_at_the_start_is_made_again() {
    let session = Session::new(launch("shy"));
    assert_eq!(session.run(1, "print a").0, [text("a\n")]);
}

#[test]
fn a_kernel_whose_ports_are_taken_starts_again() {
    let folder = tempfile::tempdir().unwrap();
    let launch = Launch { folder: Some(folder.path().to_owned()), ..launch("unlucky") };
    let session = Session::new(launch);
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
fn a_kernel_gets_its_folder_and_its_variables() {
    let folder = tempfile::tempdir().unwrap();
    let variables = [("STUDIO".to_owned(), "yes".to_owned())].into();
    let place = Some(folder.path().to_owned());
    let session = Session::new(Launch { folder: place, variables, ..launch("plain") });
    // One folder can have several names.
    let own = Path::new(&only_value(&session.run(1, "folder").0)).canonicalize();
    assert_eq!(own.unwrap(), folder.path().canonicalize().unwrap());
    assert_eq!(only_value(&session.run(2, "variable STUDIO").0), "yes");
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
