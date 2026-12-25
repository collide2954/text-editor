use text_editor_protocol::{read, write};
use text_editor_telegram_protocol::{
    Answer, Call, Chat, ChatId, ChatKind, Content, Event, FromTelegram, Message, MessageId, Reply,
    Request, Time, VERSION, chats_with_news,
};

fn chat(unread: u32, is_muted: bool) -> Chat {
    Chat {
        id: ChatId(1),
        name: "Anna".into(),
        kind: ChatKind::Person,
        unread,
        is_muted,
        when: String::new(),
        last: None,
    }
}

#[test]
fn messages_come_back_through_the_frames_of_the_host() {
    let time = Time { day: "Friday, 25 December 2026".into(), clock: "14:02".into() };
    let message = Message {
        id: MessageId(7),
        sender: "Anna".into(),
        is_own: false,
        time,
        content: Content::File { name: "a.pdf".into() },
        text: "é\n".into(),
    };
    let all = [
        FromTelegram::Reply(Reply { id: 1, result: Ok(Answer::Hello { version: VERSION }) }),
        FromTelegram::Event(Event::Message { chat: ChatId(-5), message }),
    ];
    let request = Request { id: 2, call: Call::Send { chat: ChatId(-5), text: "a".into() } };
    let mut bytes = Vec::new();
    write(&mut bytes, &request).unwrap();
    for message in &all {
        write(&mut bytes, message).unwrap();
    }
    let mut reader = bytes.as_slice();
    assert_eq!(read(&mut reader).unwrap(), Some(request));
    for message in all {
        assert_eq!(read(&mut reader).unwrap(), Some(message));
    }
}

#[test]
fn a_muted_chat_is_no_news() {
    let chats = [chat(3, false), chat(0, false), chat(9, true), chat(1, false)];
    assert_eq!(chats_with_news(&chats), 2);
}
