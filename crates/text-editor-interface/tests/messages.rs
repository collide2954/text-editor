use std::rc::Rc;

use proptest::prelude::*;
use text_editor_interface::{
    Answer, Binding, Call, Calls, ConnectionId, FileId, FromPlugin, Guide, Input, LONGEST_FRAME,
    Line, NewFile, Opened, Outcome, Pending, Piece, Problem, QuestionId, RequestId, SelectedFile,
    ServiceEvent, ToPlugin, Tone, View, ViewId, decode, difference, encode, exchange, receive,
    send,
};
use tokio::io::AsyncReadExt as _;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

#[tokio::test]
async fn messages_arrive_in_order() {
    let line = Line {
        pieces: vec![Piece { cell: 7, text: "Anna".into(), tone: Tone::New }],
        item: Some(1),
        strip: None,
    };
    let view = View {
        id: ViewId(1),
        name: "*chats*".into(),
        kind: "list".into(),
        status: "online".into(),
        is_unfinished: false,
        lines: vec![line],
        input: Some(Input { prompt: "> ".into(), text: "é".into() }),
    };
    let messages = [FromPlugin::Open(view), FromPlugin::Count(2), FromPlugin::Say(String::new())];
    let mut bytes = Vec::new();
    for message in &messages {
        send(&mut bytes, message).await.unwrap();
    }
    let mut input = bytes.as_slice();
    for message in messages {
        let body = receive(&mut input).await.unwrap().unwrap();
        assert_eq!(decode::<FromPlugin>(&body).unwrap(), message);
    }
    assert_eq!(receive(&mut input).await.unwrap(), None);
}

#[tokio::test]
async fn a_damaged_stream_is_an_error() {
    let mut bytes = Vec::new();
    send(&mut bytes, &ToPlugin::Detached).await.unwrap();
    let long = u32::try_from(LONGEST_FRAME + 1).unwrap().to_le_bytes();
    for damaged in [&bytes[..bytes.len() - 1], &bytes[..2], &long] {
        assert!(receive(&mut &*damaged).await.is_err());
    }
    assert!(decode::<ToPlugin>(&[255]).is_err());
}

#[test]
fn a_new_message_does_not_change_the_older_ones() {
    let save = Binding { keys: "C-s".into(), command: "save".into(), help: "Saves.".into() };
    let pending = Pending { number: 1, keys: "C-x".into(), next: vec![save], width: 80, lines: 6 };
    let pending = ToPlugin::Pending(Some(pending));
    assert_eq!(decode::<ToPlugin>(&encode(&pending).unwrap()).unwrap(), pending);
    let guide = FromPlugin::Guide(Guide { number: 1, lines: vec![line("a")], note: "b".into() });
    assert_eq!(decode::<FromPlugin>(&encode(&guide).unwrap()).unwrap(), guide);
    // The first byte is the number of the variant, which older plugins know.
    let service = ToPlugin::Service(ServiceEvent::Recorded(Vec::new()));
    let call = Call::LoadSecret { name: "a".into() };
    let call = FromPlugin::Call { request: RequestId(1), call };
    assert_eq!((encode(&service).unwrap()[0], encode(&call).unwrap()[0]), (8, 15));
    let typed = ToPlugin::Typed { question: QuestionId(1), text: "a".into() };
    let point = FromPlugin::Point { view: ViewId(1), line: 0, cell: 0 };
    assert_eq!((encode(&typed).unwrap()[0], encode(&point).unwrap()[0]), (10, 17));
}

#[test]
fn a_secret_is_not_in_the_debug_output() {
    let secret = "correct horse";
    let answer = Answer::Hidden(secret.into());
    let saved = Call::SaveSecret { name: "session".into(), value: secret.into() };
    let written = Call::Append { file: FileId(1), content: secret.into() };
    let loaded = Outcome::Secret(Some(secret.into()));
    let answered = ToPlugin::Replied { request: RequestId(1), result: Ok(loaded) };
    let text = format!("{answer:?} {saved:?} {written:?} {answered:?}");
    let replied = "Replied { request: RequestId(1), result: Ok(Secret(true)) }";
    assert_eq!(text, format!("Hidden SaveSecret Append {replied}"));
    let (connection, data) = (ConnectionId(1), Vec::from(secret));
    let sent = Call::Send { connection, data: data.clone() };
    let received = ServiceEvent::Received { connection, data: data.clone() };
    let loaded = Outcome::Loaded(Some(data));
    assert_eq!(
        format!("{sent:?} {received:?} {loaded:?}"),
        "Send Received(1, 13) Loaded(Some(13))"
    );
}

fn line(text: &str) -> Line {
    let piece = Piece { cell: 0, text: text.into(), tone: Tone::Plain };
    Line { pieces: vec![piece], ..Line::default() }
}

proptest! {
    #[test]
    fn a_difference_makes_the_new_lines_from_the_old(old in "[ab]{0,6}", new in "[ab]{0,6}") {
        let lines = |text: &str| -> Vec<_> {
            text.chars().map(|letter| line(&letter.to_string())).collect()
        };
        let (mut old, new) = (lines(&old), lines(&new));
        let change = difference(&old, &new);
        prop_assert_eq!(change.is_none(), old == new);
        if let Some((first, end, lines)) = change {
            old.splice(first as usize..end as usize, lines);
        }
        prop_assert_eq!(old, new);
    }
}

/// Returns the calls until now.
fn calls_of(messages: &mut UnboundedReceiver<FromPlugin>) -> Vec<(RequestId, Call)> {
    let mut calls = Vec::new();
    while let Ok(FromPlugin::Call { request, call }) = messages.try_recv() {
        calls.push((request, call));
    }
    calls
}

#[tokio::test]
async fn a_call_gets_its_own_outcome() {
    let (sender, mut messages) = unbounded_channel();
    let calls = Calls::new(sender);
    let load = |name: &str| Call::LoadSecret { name: name.into() };
    let (one, two) = (calls.call(load("one")), calls.call(load("two")));
    assert_eq!(calls_of(&mut messages), [(RequestId(1), load("one")), (RequestId(2), load("two"))]);
    let secret = Ok(Outcome::Secret(None));
    let message = ToPlugin::Replied { request: RequestId(2), result: secret };
    assert_eq!(calls.receive(message), None);
    let result = Err(Problem::Failed("The keyring is locked".into()));
    calls.receive(ToPlugin::Replied { request: RequestId(1), result });
    assert_eq!(one.await, Err("The keyring is locked".into()));
    assert_eq!(two.await, Ok(Outcome::Secret(None)));
    assert_eq!(calls.receive(ToPlugin::Detached), Some(ToPlugin::Detached));
}

#[tokio::test]
async fn a_file_that_nobody_finishes_is_deleted() {
    let (sender, mut messages) = unbounded_channel();
    let calls = Rc::new(Calls::new(sender));
    let created = |request| {
        let result = Ok(Outcome::Created { file: FileId(7) });
        calls.receive(ToPlugin::Replied { request: RequestId(request), result });
    };
    let delete = Call::Finish { file: FileId(7), is_complete: false };
    // The call is canceled before its outcome arrives.
    drop(calls.call(Call::Create { name: "plan.pdf".into() }));
    created(1);
    assert_eq!(calls_of(&mut messages)[1..], [(RequestId(2), delete.clone())]);

    let create = NewFile::create(&calls, "plan.pdf".into());
    let (file, ()) = tokio::join!(create, async { created(3) });
    drop(file.unwrap());
    assert_eq!(calls_of(&mut messages)[1..], [(RequestId(4), delete.clone())]);

    let opened = Opened { file: FileId(7), name: "plan.pdf".into(), size: 9 };
    drop(SelectedFile::new(Rc::clone(&calls), opened));
    assert_eq!(calls_of(&mut messages), [(RequestId(5), delete)]);
}

#[tokio::test]
async fn the_samples_belong_to_the_first_recording_until_its_end() {
    let (sender, _messages) = unbounded_channel();
    let calls = Calls::new(sender);
    let (first_end, mut first) = calls.record();
    let (_, mut second) = calls.record();
    let recorded = |sample| ToPlugin::Service(ServiceEvent::Recorded(vec![sample]));
    calls.receive(recorded(1));
    calls.receive(ToPlugin::Replied { request: RequestId(1), result: Ok(Outcome::Done) });
    calls.receive(recorded(2));
    assert_eq!(first_end.await, Ok(Outcome::Done));
    assert_eq!((first.recv().await, first.recv().await), (Some(vec![1]), None));
    assert_eq!(second.recv().await, Some(vec![2]));
}

#[tokio::test]
async fn the_last_messages_of_a_plugin_are_sent_before_it_ends() {
    let mut input = Vec::new();
    send(&mut input, &ToPlugin::Resized { width: 60 }).await.unwrap();
    let mut output = Vec::new();
    // The other end stays open, as the one of the editor.
    let (_editor, open) = tokio::io::duplex(1);
    let input = input.as_slice().chain(open);
    let work = async |mut messages: UnboundedReceiver<ToPlugin>,
                      editor: UnboundedSender<FromPlugin>| {
        assert_eq!(messages.recv().await, Some(ToPlugin::Resized { width: 60 }));
        editor.send(FromPlugin::Count(1)).unwrap();
        editor.send(FromPlugin::Count(2)).unwrap();
    };
    exchange(input, &mut output, work).await.unwrap();
    let mut output = output.as_slice();
    for count in [1, 2] {
        let body = receive(&mut output).await.unwrap().unwrap();
        assert_eq!(decode::<FromPlugin>(&body).unwrap(), FromPlugin::Count(count));
    }
    assert!(receive(&mut output).await.unwrap().is_none());
}

#[tokio::test]
async fn a_plugin_ends_when_the_editor_closes_the_connection() {
    let work = async |_, _| std::future::pending().await;
    exchange(&b""[..], tokio::io::sink(), work).await.unwrap();
    let error = exchange(&b"\x02\0\0\0\xff\xff"[..], tokio::io::sink(), work).await;
    assert!(error.is_err(), "a message that is not valid");
}
