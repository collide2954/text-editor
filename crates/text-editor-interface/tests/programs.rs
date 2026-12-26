use text_editor_interface::{
    Call, Calls, FromPlugin, LARGEST_OUTPUT, Outcome, Problem, Program, RequestId, ServiceEvent,
    Stream, ToPlugin,
};
use tokio::join;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const ID: RequestId = RequestId(1);

fn program() -> Program {
    Program { name: "tool".into(), arguments: vec!["list".into()], folder: "/work".into() }
}

fn print(calls: &Calls, stream: Stream, text: &[u8]) {
    let event = ServiceEvent::Printed { request: ID, stream, text: text.into() };
    assert_eq!(calls.receive(ToPlugin::Service(event)), None);
}

fn end(calls: &Calls, result: Result<Outcome, Problem>) {
    assert_eq!(calls.receive(ToPlugin::Replied { request: ID, result }), None);
}

/// Returns the last call until now.
fn last(messages: &mut UnboundedReceiver<FromPlugin>) -> Option<Call> {
    let mut last = None;
    while let Ok(FromPlugin::Call { call, .. }) = messages.try_recv() {
        last = Some(call);
    }
    last
}

#[tokio::test]
async fn the_output_arrives_while_the_program_runs() {
    let (sender, mut messages) = unbounded_channel();
    let calls = Calls::new(sender);
    let variables = vec![("LANG".to_owned(), "C".to_owned())];
    let mut running = calls.start(program(), variables.clone());
    assert_eq!(last(&mut messages), Some(Call::Start { program: program(), variables }));
    print(&calls, Stream::Output, b"one");
    assert_eq!(running.next().await, Some((Stream::Output, b"one".to_vec())));
    print(&calls, Stream::Errors, b"two");
    end(&calls, Ok(Outcome::Exited { code: Some(3) }));
    assert_eq!(running.next().await, Some((Stream::Errors, b"two".to_vec())));
    assert_eq!(running.next().await, None);
    assert_eq!(running.end().await, Ok(Some(3)));
    assert_eq!(last(&mut messages), None);
}

#[tokio::test]
async fn a_program_ends_with_its_caller() {
    let (sender, mut messages) = unbounded_channel();
    let calls = Calls::new(sender);
    drop(calls.start(program(), Vec::new()));
    assert_eq!(last(&mut messages), Some(Call::Stop { request: ID }));
    // The rest of the output has no receiver.
    print(&calls, Stream::Output, b"late");
    end(&calls, Ok(Outcome::Exited { code: Some(143) }));
}

#[tokio::test]
async fn a_stopped_program_still_has_its_output_and_its_end() {
    let (sender, mut messages) = unbounded_channel();
    let calls = Calls::new(sender);
    let mut running = calls.start(program(), Vec::new());
    running.stop();
    assert_eq!(last(&mut messages), Some(Call::Stop { request: ID }));
    print(&calls, Stream::Output, b"late");
    end(&calls, Ok(Outcome::Exited { code: Some(143) }));
    assert_eq!(running.next().await, Some((Stream::Output, b"late".to_vec())));
    assert_eq!(running.next().await, None);
    assert_eq!(running.end().await, Ok(Some(143)));
}

#[tokio::test]
async fn a_program_runs_until_its_end() {
    let (sender, mut messages) = unbounded_channel();
    let calls = Calls::new(sender);
    let (output, ()) = join!(calls.run(program(), Vec::new()), async {
        print(&calls, Stream::Output, b"on");
        print(&calls, Stream::Errors, b"warning");
        print(&calls, Stream::Output, b"e");
        end(&calls, Ok(Outcome::Exited { code: Some(0) }));
    });
    let output = output.unwrap();
    assert_eq!(
        (output.code, &*output.output, &*output.errors),
        (Some(0), &b"one"[..], &b"warning"[..])
    );
    assert_eq!(format!("{output:?}"), "ProgramOutput(Some(0), 3, 7)");
    assert!(matches!(last(&mut messages), Some(Call::Start { .. })));
}

#[tokio::test]
async fn a_program_that_does_not_start_is_an_error() {
    let (sender, _messages) = unbounded_channel();
    let calls = Calls::new(sender);
    let (output, ()) = join!(calls.run(program(), Vec::new()), async {
        end(&calls, Err(Problem::Failed("tool is not installed".into())));
    });
    assert_eq!(output, Err("tool is not installed".into()));
}

#[tokio::test]
async fn a_program_with_too_much_output_ends() {
    let (sender, mut messages) = unbounded_channel();
    let calls = Calls::new(sender);
    let (output, ()) = join!(calls.run(program(), Vec::new()), async {
        print(&calls, Stream::Output, &vec![0; LARGEST_OUTPUT]);
        print(&calls, Stream::Errors, b"one");
        print(&calls, Stream::Output, b"one");
    });
    assert_eq!(output, Err("The output of tool is too large".into()));
    assert_eq!(last(&mut messages), Some(Call::Stop { request: ID }));
}
