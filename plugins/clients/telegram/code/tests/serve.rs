#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use shared::{
    Computer, Fake, NOW, NewsSender, anna, clock, dialog, from, offline, own, with_calls,
};
use text_editor_interface::{Calls, FileId, Opened, RATE, SelectedFile};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, sleep, timeout};
use wasm_plugin_telegram::messages::{
    Answer, Call, Chat, ChatId, Content, Event, Form, FromTelegram, MessageId, Original, Problem,
    Question, Reply, Request, Secret, State,
};
use wasm_plugin_telegram::telegram::{Attachment, Dialog, Failure, Message, News, Reaction};
use wasm_plugin_telegram::voice::{Decoder, Encoder};
use wasm_plugin_telegram::{LONGEST_CAPTION, LONGEST_TEXT, PAGE, serve};

const ANNA: ChatId = ChatId(1);

/// The window of the test.
struct Window {
    editor: Rc<Calls>,
    calls: Option<UnboundedSender<Request>>,
    heard: UnboundedReceiver<FromTelegram>,
    events: Vec<Event>,
    next: Cell<u64>,
}

impl Window {
    fn send(&self, call: Call) -> u64 {
        let id = self.next.replace(self.next.get() + 1);
        self.calls.as_ref().unwrap().send(Request { id, call }).unwrap();
        id
    }

    /// Returns the next message. The test fails if the client is silent for a day.
    async fn next(&mut self) -> Option<FromTelegram> {
        timeout(Duration::from_hours(24), self.heard.recv()).await.unwrap()
    }

    async fn answer(&mut self, wanted: u64) -> Result<Answer, Problem> {
        loop {
            match self.next().await.unwrap() {
                FromTelegram::Reply(Reply { id, result }) if id == wanted => return result,
                FromTelegram::Reply(reply) => panic!("{reply:?}"),
                FromTelegram::Event(event) => self.events.push(event),
            }
        }
    }

    async fn call(&mut self, call: Call) -> Result<Answer, Problem> {
        let id = self.send(call);
        self.answer(id).await
    }

    async fn event(&mut self) -> Event {
        match self.next().await.unwrap() {
            FromTelegram::Event(event) => event,
            FromTelegram::Reply(reply) => panic!("{reply:?}"),
        }
    }

    async fn chats(&mut self) -> Vec<(String, u32)> {
        loop {
            if let Event::Chats(chats) = self.event().await {
                let line = |chat: Chat| (chat.name, chat.unread);
                return chats.into_iter().map(line).collect();
            }
        }
    }

    /// Waits for the first list.
    async fn start(&mut self) {
        assert_eq!(self.event().await, Event::State(State::Connecting));
        assert_eq!(self.event().await, Event::State(State::Online));
        assert!(matches!(self.event().await, Event::Chats(_)));
    }

    /// Waits until the client knows that the user is not signed in.
    async fn start_without_session(&mut self) {
        assert_eq!(self.event().await, Event::State(State::Connecting));
        assert_eq!(self.event().await, Event::State(State::SignedOut));
    }

    /// Returns the next question of the sign-in.
    async fn question(&mut self) -> Question {
        loop {
            match self.event().await {
                Event::Question(question) => return question,
                Event::Note(_) => {}
                event => panic!("{event:?}"),
            }
        }
    }

    /// Closes the connection, and returns the remaining messages.
    async fn close(&mut self) -> Vec<FromTelegram> {
        self.calls = None;
        let mut rest = Vec::new();
        while let Some(message) = self.next().await {
            rest.push(message);
        }
        rest
    }
}

/// Runs the client and a window until both end.
async fn with(fake: &Fake, computer: &Computer, test: impl AsyncFnOnce(&mut Window)) {
    let (calls, requests) = unbounded_channel();
    let (sender, heard) = unbounded_channel();
    with_calls(computer, async |editor| {
        let (editor, calls) = (Rc::clone(editor), Some(calls));
        let next = Cell::new(1);
        let mut window = Window { editor, calls, heard, events: Vec::new(), next };
        let editor = Rc::clone(&window.editor);
        let program = async {
            let tell = move |message| sender.send(message).unwrap();
            serve(fake, &clock(), &editor, requests, tell).await;
        };
        let test = async {
            test(&mut window).await;
            window.close().await;
        };
        tokio::join!(program, test);
    })
    .await;
}

fn message(news: &NewsSender, id: i32) {
    news.send(Ok(News::Message { chat: ANNA, message: from("Anna", id) })).unwrap();
}

fn texts(answer: Result<Answer, Problem>) -> (Vec<String>, bool) {
    let Ok(Answer::Messages { messages, is_start }) = answer else { panic!("{answer:?}") };
    (messages.into_iter().map(|message| message.text).collect(), is_start)
}

#[tokio::test(start_paused = true)]
async fn without_a_session_the_client_waits_for_a_sign_in() {
    let (fake, _news) = Fake::new(vec![]);
    let damaged = Computer::default();
    damaged.secret.replace(Some(b"other".to_vec()));
    for computer in [Computer::default(), damaged] {
        with(&fake, &computer, async |window| {
            window.start_without_session().await;
            let read = Call::Read { chat: ANNA, before: None };
            assert_eq!(window.call(read).await, Err(Problem::SignedOut));
            assert_eq!(window.call(Call::SignOut).await, Err(Problem::SignedOut));
        })
        .await;
    }
    fake.fail("connect", Failure::SignedOut);
    with(&fake, &Computer::with_secrets(), async |window| window.start_without_session().await)
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_closed_keyring_ends_the_client() {
    let (fake, _news) = Fake::new(vec![]);
    let closed = Computer::default();
    closed.locked.set(Some("The store is closed"));
    with(&fake, &closed, async |window| {
        assert_eq!(window.event().await, Event::State(State::Connecting));
        let failed = State::Failed("The store is closed".into());
        assert_eq!(window.event().await, Event::State(failed));
        assert_eq!(window.next().await, None);
    })
    .await;
}

/// The answers of a new user without a password.
const ANSWERS: [(Question, &str); 4] = [
    (Question::ApiId, "42"),
    (Question::ApiHash, "0123456789abcdef0123456789abcdef"),
    (Question::Phone, "+1 555 010 0199"),
    (Question::Code, "12345"),
];

#[tokio::test(start_paused = true)]
async fn the_window_signs_in_and_gets_the_chats() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    fake.world.borrow_mut().code = "12345".into();
    let computer = Computer::default();
    with(&fake, &computer, async |window| {
        window.start_without_session().await;
        let id = window.send(Call::SignIn);
        for (question, answer) in ANSWERS {
            assert_eq!(window.question().await, question);
            window.send(Call::Answer { text: Secret(answer.into()) });
        }
        assert_eq!(window.answer(id).await, Ok(Answer::Done));
        assert!(computer.has_secrets());
        assert_eq!(window.event().await, Event::State(State::Connecting));
        assert_eq!(window.event().await, Event::State(State::Online));
        assert_eq!(window.chats().await, [("Anna".into(), 0)]);
    })
    .await;
    assert_eq!(fake.calls(), ["code for +15550100199"]);
}

#[tokio::test(start_paused = true)]
async fn a_canceled_sign_in_can_start_again() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    let computer = Computer::default();
    with(&fake, &computer, async |window| {
        window.start_without_session().await;
        let id = window.send(Call::SignIn);
        assert_eq!(window.question().await, Question::ApiId);
        window.send(Call::Cancel { id: id + 100 });
        let read = Call::Read { chat: ANNA, before: None };
        assert_eq!(window.call(read).await, Err(Problem::SignedOut), "the question stays open");
        window.send(Call::Cancel { id });
        assert_eq!(window.answer(id).await, Err(Problem::Canceled));
        // An answer that arrives too late does not count for the next sign-in.
        window.send(Call::Answer { text: Secret("42".into()) });

        let id = window.send(Call::SignIn);
        for _ in 0..3 {
            assert_eq!(window.question().await, Question::ApiId);
            window.send(Call::Answer { text: Secret("my id".into()) });
        }
        let Err(Problem::System(reason)) = window.answer(id).await else { panic!() };
        assert_eq!(reason, "You are not signed in");
    })
    .await;
    assert!(!computer.has_secrets() && fake.calls().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_chat_comes_page_by_page() {
    let (fake, _news) = Fake::new(vec![anna(70)]);
    let all = (1..=70).map(|id| from("Anna", id)).collect();
    fake.world.borrow_mut().messages.insert(ANNA, all);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        let (page, is_start) = texts(window.call(Call::Read { chat: ANNA, before: None }).await);
        assert_eq!((page.len(), is_start), (PAGE, false));
        assert_eq!((page[0].as_str(), page[49].as_str()), ("Message 21", "Message 70"));
        let before = Some(MessageId(21));
        let (page, is_start) = texts(window.call(Call::Read { chat: ANNA, before }).await);
        assert_eq!((page.len(), is_start), (20, true));
        let stranger = Call::Read { chat: ChatId(9), before: None };
        assert_eq!(window.call(stranger).await, Err(Problem::UnknownChat));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_original_of_a_reply_comes_alone() {
    let (fake, news) = Fake::new(vec![anna(5)]);
    let original = Some(Original { id: MessageId(1), quote: "one".into() });
    let reply = Message { original: original.clone(), is_edited: true, ..from("Anna", 5) };
    fake.world.borrow_mut().messages.insert(ANNA, vec![from("Anna", 1), reply]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        let find = |chat| Call::Find { chat, messages: vec![MessageId(1), MessageId(2)] };
        let found = window.call(find(ANNA)).await;
        let Ok(Answer::Found(found)) = found else { panic!("{found:?}") };
        assert_eq!(found.iter().map(|one| one.text.as_str()).collect::<Vec<_>>(), ["Message 1"]);
        assert_eq!(window.call(find(ChatId(9))).await, Err(Problem::UnknownChat));

        let page = window.call(Call::Read { chat: ANNA, before: None }).await;
        let Ok(Answer::Messages { messages, .. }) = page else { panic!("{page:?}") };
        assert_eq!((&messages[1].original, messages[1].is_edited), (&original, true));
        let reaction = Reaction { emoji: "\u{2764}".into(), count: 2, is_own: Some(true) };
        let (message, reactions) = (MessageId(5), vec![reaction]);
        news.send(Ok(News::Reactions { chat: ANNA, message, reactions })).unwrap();
        let Event::Reactions { chat: ANNA, message: MessageId(5), reactions } =
            window.event().await
        else {
            panic!()
        };
        assert_eq!((reactions[0].count, reactions[0].is_own), (2, true));

        fake.fail("find", offline());
        assert_eq!(window.call(find(ANNA)).await, Err(Problem::Offline));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_new_message_reaches_the_window_with_a_new_count() {
    let (fake, news) = Fake::new(vec![dialog(2, "Ben", 9), anna(5)]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        message(&news, 10);
        let Event::Message { chat: ANNA, message } = window.event().await else { panic!() };
        assert_eq!((message.text.as_str(), message.time.clock.as_str()), ("Message 10", "19:45"));
        assert_eq!(window.chats().await, [("Anna".into(), 1), ("Ben".into(), 0)]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn messages_go_out_in_their_order() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        let send =
            |text: &str| window.send(Call::Send { chat: ANNA, text: text.into(), original: None });
        let ids = ["one", "two", "three"].map(send);
        for id in ids {
            assert!(matches!(window.answer(id).await, Ok(Answer::Sent(Some(_)))));
        }
        assert_eq!(fake.calls(), ["send to 1: one", "send to 1: two", "send to 1: three"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_reply_goes_out_with_its_original() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        let original = Some(MessageId(5));
        let whole = original.map(Original::whole);
        let reply = Call::Send { chat: ANNA, text: "yes".into(), original };
        let answer = window.call(reply).await;
        let Ok(Answer::Sent(Some(message))) = answer else { panic!("{answer:?}") };
        assert_eq!(message.original, whole);
        let recording = window.send(Call::Record);
        sleep(Duration::from_secs(1)).await;
        let voice = window.send(Call::SendVoice { chat: ANNA, recording, original });
        assert_eq!(window.answer(recording).await, Ok(Answer::Done));
        let answer = window.answer(voice).await;
        let Ok(Answer::Sent(Some(message))) = answer else { panic!("{answer:?}") };
        assert_eq!(message.original, whole);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_reaction_of_the_user_replaces_the_old_one() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    let reaction = |emoji: &str, count, is_own| Reaction { emoji: emoji.into(), count, is_own };
    let reactions = vec![reaction("a", 2, Some(true)), reaction("b", 1, Some(false))];
    let message = Message { reactions, ..from("Anna", 5) };
    fake.world.borrow_mut().messages.insert(ANNA, vec![message]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        assert!(window.call(Call::Read { chat: ANNA, before: None }).await.is_ok());
        let mut react = async |emoji: Option<&str>| {
            let (message, emoji) = (MessageId(5), emoji.map(str::to_owned));
            let result = window.call(Call::React { chat: ANNA, message, emoji }).await;
            assert_eq!(result, Ok(Answer::Done));
            let Event::Reactions { reactions, .. } = window.event().await else { panic!() };
            let line = |one: &wasm_plugin_telegram::messages::Reaction| {
                format!("{}{}{}", one.emoji, one.count, if one.is_own { " own" } else { "" })
            };
            reactions.iter().map(line).collect::<Vec<_>>()
        };
        assert_eq!(react(Some("b")).await, ["a1", "b2 own"]);
        assert_eq!(react(Some("c")).await, ["a1", "b1", "c1 own"]);
        assert_eq!(react(None).await, ["a1", "b1"]);
        let calls =
            ["react Some(\"b\") to 5 of 1", "react Some(\"c\") to 5 of 1", "react None to 5 of 1"];
        assert_eq!(fake.calls(), calls);

        fake.fail("react", Failure::Refused("not here".into()));
        let call = Call::React { chat: ANNA, message: MessageId(5), emoji: None };
        assert_eq!(window.call(call).await, Err(Problem::Refused("not here".into())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_message_of_the_user_is_changed_and_deleted() {
    let (fake, _news) = Fake::new(vec![anna(4)]);
    let picture = Message { content: Content::Picture { size: [4, 3] }, ..own(5) };
    fake.world.borrow_mut().messages.insert(ANNA, vec![from("Anna", 4), picture, own(6)]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        assert!(window.call(Call::Read { chat: ANNA, before: None }).await.is_ok());
        let edit = |message, text: &str| Call::Edit {
            chat: ANNA,
            message: MessageId(message),
            text: text.into(),
        };
        assert_eq!(window.call(edit(6, "new")).await, Ok(Answer::Done));
        let Event::Message { message, .. } = window.event().await else { panic!() };
        assert_eq!((message.text.as_str(), message.is_edited), ("new", true));
        let long = "a".repeat(LONGEST_CAPTION + 1);
        assert!(matches!(window.call(edit(5, &long)).await, Err(Problem::Refused(_))));
        assert_eq!(window.call(edit(6, &long)).await, Ok(Answer::Done));
        let longer = "a".repeat(LONGEST_TEXT + 1);
        assert_eq!(window.call(edit(6, &longer)).await, Err(Problem::TooLong));
        let gone = Err(Problem::Refused("The message was deleted".into()));
        assert_eq!(window.call(edit(9, "new")).await, gone);
        window.events.clear();

        let delete = || Call::Delete { chat: ANNA, message: MessageId(6) };
        fake.fail("delete", Failure::Refused("not this one".into()));
        assert_eq!(window.call(delete()).await, Err(Problem::Refused("not this one".into())));
        assert_eq!(window.call(delete()).await, Ok(Answer::Done));
        let deleted = Event::Deleted { chat: ANNA, messages: vec![MessageId(6)] };
        assert_eq!(window.event().await, deleted);
        assert_eq!(fake.calls().last().map(String::as_str), Some("delete 6 of 1"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_reactions_to_visible_messages_are_requested_again() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    let old = vec![Reaction { emoji: "a".into(), count: 1, is_own: Some(false) }];
    let message = Message { reactions: old, ..from("Anna", 5) };
    fake.world.borrow_mut().messages.insert(ANNA, vec![message]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        assert!(window.call(Call::Read { chat: ANNA, before: None }).await.is_ok());
        let start = Instant::now();
        let watch = |messages: &[i32]| {
            let messages = messages.iter().map(|id| MessageId(*id)).collect();
            Call::Watch { chat: ANNA, messages }
        };
        let two = || {
            let new = vec![Reaction { emoji: "a".into(), count: 2, is_own: Some(false) }];
            vec![(MessageId(5), new)]
        };
        window.send(watch(&[5]));
        // Without a change, there is no event.
        sleep(Duration::from_secs(50)).await;
        assert_eq!(fake.calls(), ["reactions to [5] of 1", "reactions to [5] of 1"]);
        fake.world.borrow_mut().reactions = two();
        let Event::Reactions { reactions, .. } = window.event().await else { panic!() };
        assert_eq!((reactions[0].count, start.elapsed().as_secs()), (2, 60));
        assert_eq!(fake.calls().len(), 1);

        window.send(watch(&[]));
        sleep(Duration::from_hours(1)).await;
        assert_eq!(fake.calls().len(), 0);
        fake.fail("reactions", Failure::Refused("too many requests".into()));
        window.send(watch(&[5]));
        sleep(Duration::from_hours(1)).await;
        assert!(fake.world.borrow().failures.is_empty(), "there was a request");
        assert_eq!(fake.calls().len(), 0, "a refused request is not repeated");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_text_that_telegram_would_refuse_does_not_go_out() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        let send = |text: String| Call::Send { chat: ANNA, text, original: None };
        // Each of these characters has two code units.
        let long = "😀".repeat(LONGEST_TEXT / 2);
        assert!(window.call(send(long.clone())).await.is_ok());
        assert_eq!(window.call(send(long + "a")).await, Err(Problem::TooLong));
        assert!(matches!(window.call(send(" \n".into())).await, Err(Problem::Refused(_))));
        assert_eq!(fake.calls().len(), 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn only_the_first_look_at_a_message_goes_to_telegram() {
    let unread = Dialog { unread: 2, read_up_to: MessageId(3), ..anna(5) };
    let (fake, _news) = Fake::new(vec![unread]);
    let all = (1..=5).map(|id| from("Anna", id)).collect();
    fake.world.borrow_mut().messages.insert(ANNA, all);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        window.call(Call::Read { chat: ANNA, before: None }).await.unwrap();
        for id in [2, 4, 4, 3, 5, 5] {
            window.send(Call::Seen { chat: ANNA, message: MessageId(id) });
        }
        assert_eq!(window.chats().await, [("Anna".into(), 1)]);
        assert_eq!(window.chats().await, [("Anna".into(), 0)]);
        assert_eq!(fake.calls(), ["read 1 up to 4", "read 1 up to 5"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_message_that_may_be_lost_is_not_called_sent() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    fake.fail("send", offline());
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        let send = |text: &str| Call::Send { chat: ANNA, text: text.into(), original: None };
        assert_eq!(window.call(send("one")).await, Err(Problem::Unsure));
        assert!(matches!(window.event().await, Event::State(State::Offline(_))));
        // The client is offline now, so it does not send anything.
        assert_eq!(window.call(send("two")).await, Err(Problem::Offline));
        assert_eq!(window.event().await, Event::State(State::Online));
        assert!(window.call(send("three")).await.is_ok());
        assert_eq!(fake.calls(), ["send to 1: three"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_pauses_without_a_connection_grow_up_to_a_minute() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    for _ in 0..8 {
        fake.fail("list", offline());
    }
    with(&fake, &Computer::with_secrets(), async |window| {
        window.event().await;
        let mut last = Instant::now();
        let mut pauses = Vec::new();
        while matches!(window.event().await, Event::State(State::Offline(_))) {
            pauses.push(last.elapsed().as_secs());
            last = Instant::now();
        }
        assert_eq!(pauses, [0, 2, 4, 8, 16, 32, 60, 60]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn what_was_seen_without_a_connection_is_told_later() {
    let unread = Dialog { unread: 2, read_up_to: MessageId(3), ..anna(5) };
    let (fake, news) = Fake::new(vec![unread]);
    fake.world.borrow_mut().messages.insert(ANNA, vec![from("Anna", 4), from("Anna", 5)]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        window.call(Call::Read { chat: ANNA, before: None }).await.unwrap();
        news.send(Err(offline())).unwrap();
        assert!(matches!(window.event().await, Event::State(State::Offline(_))));
        for id in [5, 4] {
            window.send(Call::Seen { chat: ANNA, message: MessageId(id) });
        }
        assert_eq!(window.event().await, Event::State(State::Online));
        assert_eq!(window.chats().await, [("Anna".into(), 0)]);
        assert_eq!(fake.calls(), ["read 1 up to 5"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_chat_that_missed_messages_is_read_again() {
    let (fake, news) = Fake::new(vec![anna(5)]);
    fake.world.borrow_mut().messages.insert(ANNA, vec![from("Anna", 5)]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        window.call(Call::Read { chat: ANNA, before: None }).await.unwrap();
        fake.world.borrow_mut().listing.dialogs = vec![anna(8)];
        news.send(Err(offline())).unwrap();
        assert!(matches!(window.event().await, Event::State(State::Offline(_))));
        assert_eq!(window.event().await, Event::Outdated { chat: ANNA });
        assert_eq!(window.event().await, Event::State(State::Online));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_new_chat_brings_a_new_list() {
    let (fake, news) = Fake::new(vec![anna(5)]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        let ben = Dialog { unread: 1, read_up_to: MessageId(0), ..dialog(2, "Ben", 6) };
        fake.world.borrow_mut().listing.dialogs = vec![ben, anna(5)];
        let news_of_ben = || News::Message { chat: ChatId(2), message: from("Ben", 6) };
        news.send(Ok(news_of_ben())).unwrap();
        assert_eq!(window.chats().await, [("Ben".into(), 1), ("Anna".into(), 0)]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_session_that_another_device_ended_needs_a_sign_in() {
    let (fake, news) = Fake::new(vec![anna(5)]);
    let computer = Computer::with_secrets();
    with(&fake, &computer, async |window| {
        window.start().await;
        news.send(Err(Failure::SignedOut)).unwrap();
        assert_eq!(window.event().await, Event::State(State::SignedOut));
        assert!(computer.has_secrets(), "the next sign-in needs the identity");
        fake.world.borrow_mut().is_signed_in = false;
        window.send(Call::SignIn);
        assert_eq!(window.question().await, Question::Phone);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn one_command_signs_out() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    let computer = Computer::with_secrets();
    fake.fail("sign_out", Failure::Refused("Not now".into()));
    with(&fake, &computer, async |window| {
        window.start().await;
        assert_eq!(window.call(Call::SignOut).await, Err(Problem::Refused("Not now".into())));
        assert!(computer.has_secrets());
        assert_eq!(window.call(Call::SignOut).await, Ok(Answer::Done));
        assert!(!computer.has_secrets());
        assert_eq!(window.event().await, Event::State(State::SignedOut));
        assert_eq!(window.call(Call::SignOut).await, Err(Problem::SignedOut));
    })
    .await;
    assert_eq!(fake.calls(), ["sign out"]);
}

#[tokio::test(start_paused = true)]
async fn a_message_still_goes_out_when_the_window_closes() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        window.send(Call::Send { chat: ANNA, text: "bye".into(), original: None });
        assert_eq!(window.close().await.len(), 2);
    })
    .await;
    assert_eq!(fake.calls(), ["send to 1: bye"]);
}

fn attachment(name: &str, media_type: &str, size: usize) -> Attachment {
    let (name, media_type) = (name.into(), media_type.into());
    Attachment { name, media_type, size: size as u64, time: NOW }
}

/// Creates a chat whose message with the number 5 has a file.
fn with_file(attachment: Attachment, bytes: Vec<u8>) -> (Fake, NewsSender) {
    let (fake, news) = Fake::new(vec![anna(5)]);
    fake.world.borrow_mut().files.insert(MessageId(5), (attachment, bytes));
    (fake, news)
}

const FILE: MessageId = MessageId(5);

/// The file that the user has selected.
const PLAN: FileId = FileId(1);

fn plan(window: &Window) -> Rc<SelectedFile> {
    let file = Opened { file: PLAN, name: "plan.pdf".into(), size: 2500 };
    Rc::new(SelectedFile::new(Rc::clone(&window.editor), file))
}

#[tokio::test(start_paused = true)]
async fn a_picture_comes_as_pixels_that_fit() {
    let picture = include_bytes!("shared/picture.jpg").to_vec();
    let (fake, _news) = with_file(attachment("", "image/jpeg", picture.len()), picture);
    fake.world.borrow_mut().files.insert(MessageId(6), (attachment("", "", 3), b"abc".into()));
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        let picture = |message, size| Call::Picture { chat: ANNA, message, size };
        let answer = window.call(picture(FILE, [60, 60])).await;
        let Ok(Answer::Picture { size: [60, 40], pixels }) = answer else { panic!("{answer:?}") };
        assert_eq!(pixels.len(), 60 * 40 * 4);
        // The left half of the picture is red, and the right half is blue.
        let pixel = |x: usize| &pixels[(20 * 60 + x) * 4..][..4];
        assert!(matches!(pixel(10), [200..=255, 0..50, 0..50, 255]), "{:?}", pixel(10));
        assert!(matches!(pixel(50), [0..50, 0..50, 200..=255, 255]), "{:?}", pixel(50));
        assert!(matches!(
            window.call(picture(MessageId(6), [60, 60])).await,
            Err(Problem::Refused(_))
        ));
        let missing = Err(Problem::Refused("The message was deleted".into()));
        assert_eq!(window.call(picture(MessageId(7), [60, 60])).await, missing);
        assert_eq!(fake.calls()[0], "download Picture([60, 60]) of 5");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_file_is_saved_under_its_name() {
    let bytes = vec![7; 2500];
    let (fake, _news) = with_file(attachment("plan.pdf", "", 2500), bytes.clone());
    fake.world.borrow_mut().delay = Duration::from_secs(1);
    let computer = Computer::with_secrets();
    with(&fake, &computer, async |window| {
        window.start().await;
        let id = window.send(Call::Save { chat: ANNA, message: FILE });
        // The other requests do not wait for the file.
        assert!(
            window
                .call(Call::Send { chat: ANNA, text: "one".into(), original: None })
                .await
                .is_ok()
        );
        assert_eq!(window.answer(id).await, Ok(Answer::Saved { path: "plan.pdf".into() }));
        let progress = window.events.iter().filter_map(|event| match event {
            Event::Progress { id: one, done, total: Some(2500) } if *one == id => Some(*done),
            _ => None,
        });
        assert_eq!(progress.collect::<Vec<_>>(), [0, 1000, 2000, 2500]);
    })
    .await;
    assert_eq!(computer.downloads.take(), [("plan.pdf".to_owned(), bytes)].into());
}

#[tokio::test(start_paused = true)]
async fn a_download_that_stops_leaves_no_file() {
    let (fake, _news) = with_file(attachment("plan.pdf", "", 2500), vec![7; 2500]);
    let computer = Computer::with_secrets();
    with(&fake, &computer, async |window| {
        window.start().await;
        let save = || Call::Save { chat: ANNA, message: FILE };
        fake.fail("part", offline());
        assert_eq!(window.call(save()).await, Err(Problem::Offline));
        // A download without progress ends after some time.
        fake.world.borrow_mut().delay = Duration::from_hours(1);
        assert_eq!(window.call(save()).await, Err(Problem::Offline));
        let id = window.send(save());
        while !matches!(window.event().await, Event::Progress { .. }) {}
        assert_eq!(computer.names(), ["plan.pdf.part"]);
        window.send(Call::Cancel { id });
        assert_eq!(window.answer(id).await, Err(Problem::Canceled));
        sleep(Duration::from_millis(1)).await;
        assert_eq!(computer.names(), [""; 0]);
        window.send(save());
        while !matches!(window.event().await, Event::Progress { .. }) {}
    })
    .await;
    assert_eq!(computer.names(), [""; 0], "the window closed its connection");
}

#[tokio::test(start_paused = true)]
async fn a_file_of_the_user_is_sent_with_its_caption() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    let computer = Computer::with_secrets();
    computer.selected.borrow_mut().insert(PLAN, vec![7; 2500]);
    with(&fake, &computer, async |window| {
        window.start().await;
        let file = plan(window);
        let send = |form, text: String| {
            let file = Rc::clone(&file);
            Call::SendFile { chat: ANNA, file, form, text, original: None }
        };
        let long = "a".repeat(LONGEST_CAPTION + 1);
        assert!(matches!(window.call(send(Form::File, long)).await, Err(Problem::Refused(_))));
        let answer = window.call(send(Form::File, "one".into())).await;
        let Ok(Answer::Sent(Some(message))) = answer else { panic!("{answer:?}") };
        assert_eq!((message.id, message.text.as_str()), (MessageId(6), "one"));
        assert!(window.call(send(Form::Picture, String::new())).await.is_ok());
        assert_eq!(
            fake.calls(),
            ["send the file plan.pdf to 1: one", "send the picture plan.pdf to 1: "]
        );
        assert_eq!(fake.world.borrow().files[&MessageId(6)].1, vec![7; 2500]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_upload_that_fails_is_not_sent() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    let computer = Computer::with_secrets();
    computer.selected.borrow_mut().insert(PLAN, vec![7; 2500]);
    with(&fake, &computer, async |window| {
        window.start().await;
        let file = plan(window);
        let send = || {
            let (file, text) = (Rc::clone(&file), String::new());
            Call::SendFile { chat: ANNA, file, form: Form::File, text, original: None }
        };
        fake.fail("upload", offline());
        assert_eq!(window.call(send()).await, Err(Problem::Offline));
        // Telegram has possibly received the message.
        fake.fail("send_file", offline());
        assert_eq!(window.call(send()).await, Err(Problem::Unsure));
        fake.world.borrow_mut().delay = Duration::from_hours(1);
        assert_eq!(window.call(send()).await, Err(Problem::Offline));
        let id = window.send(send());
        window.send(Call::Cancel { id });
        assert_eq!(window.answer(id).await, Err(Problem::Canceled));
        assert_eq!(fake.calls(), [""; 0]);
    })
    .await;
}

/// Returns a voice message with silence.
fn voice(seconds: usize) -> Vec<u8> {
    let mut encoder = Encoder::new().unwrap();
    encoder.push(&vec![0; seconds * RATE as usize]).unwrap();
    encoder.finish().unwrap().bytes
}

#[tokio::test(start_paused = true)]
async fn a_voice_message_plays_until_its_end_or_the_next_one() {
    let (fake, _news) = with_file(attachment("", "audio/ogg", 1), voice(2));
    let computer = Computer::with_secrets();
    with(&fake, &computer, async |window| {
        window.start().await;
        let play = || Call::Play { chat: ANNA, message: FILE };
        assert_eq!(window.call(play()).await, Ok(Answer::Done));
        assert_eq!(computer.sound.take(), ["play", "end at 2s"]);
        assert_eq!(fake.calls(), ["download File of 5", "played 5 of 1"]);
        let last = window.events.iter().rev().find_map(|event| match event {
            Event::Progress { done, total: None, .. } => Some(*done),
            _ => None,
        });
        assert_eq!(last, Some(2000));

        let first = window.send(play());
        while !matches!(window.event().await, Event::Progress { done: 1000, .. }) {}
        let second = window.send(play());
        assert_eq!(window.answer(first).await, Err(Problem::Canceled));
        assert_eq!(window.answer(second).await, Ok(Answer::Done));
        assert_eq!(computer.sound.take(), ["play", "stop", "play", "end at 2s"]);
        computer.sound_error.set(Some("There is no speaker"));
        assert_eq!(window.call(play()).await, Err(Problem::System("There is no speaker".into())));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_recording_is_sent_as_a_voice_message() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    let computer = Computer::with_secrets();
    with(&fake, &computer, async |window| {
        window.start().await;
        let recording = window.send(Call::Record);
        while !matches!(window.event().await, Event::Progress { done: 3000, total: None, .. }) {}
        let busy = Err(Problem::Refused("A voice message is being recorded".into()));
        assert_eq!(window.call(Call::Record).await, busy);
        fake.fail("upload", offline());
        let send = || Call::SendVoice { chat: ANNA, recording, original: None };
        let id = window.send(send());
        assert_eq!(window.answer(recording).await, Ok(Answer::Done));
        assert_eq!(window.answer(id).await, Err(Problem::Offline));
        // The recording is still there after a failure.
        assert!(matches!(window.call(send()).await, Ok(Answer::Sent(Some(_)))));
        assert_eq!(fake.calls(), ["send the voice message voice.ogg to 1: "]);
        let missing = Err(Problem::Refused("The recording does not exist".into()));
        assert_eq!(window.call(send()).await, missing);

        let bytes = fake.world.borrow().files[&MessageId(6)].1.clone();
        let mut decoder = Decoder::new(bytes).unwrap();
        let mut samples = vec![0; 10 * RATE as usize];
        let count = decoder.read(&mut samples);
        assert_eq!(count, 3 * RATE as usize);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_canceled_recording_is_deleted() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    let computer = Computer::with_secrets();
    with(&fake, &computer, async |window| {
        window.start().await;
        let recording = window.send(Call::Record);
        while !matches!(window.event().await, Event::Progress { done: 1000, .. }) {}
        window.send(Call::Cancel { id: recording });
        assert_eq!(window.answer(recording).await, Err(Problem::Canceled));
        let missing = Err(Problem::Refused("The recording does not exist".into()));
        assert_eq!(
            window.call(Call::SendVoice { chat: ANNA, recording, original: None }).await,
            missing
        );
        computer.sound_error.set(Some("There is no microphone"));
        let error = Err(Problem::System("There is no microphone".into()));
        assert_eq!(window.call(Call::Record).await, error);
        computer.sound_error.set(None);
        let next = window.send(Call::Record);
        while !matches!(window.event().await, Event::Progress { done: 1000, .. }) {}
        window.send(Call::Cancel { id: next });
        assert_eq!(window.answer(next).await, Err(Problem::Canceled));
        assert_eq!(fake.calls(), [""; 0]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_recording_continues_without_a_connection() {
    let (fake, news) = Fake::new(vec![anna(5)]);
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        let recording = window.send(Call::Record);
        news.send(Err(offline())).unwrap();
        while !matches!(window.event().await, Event::State(State::Offline(_))) {}
        let send = || Call::SendVoice { chat: ANNA, recording, original: None };
        assert_eq!(window.call(send()).await, Err(Problem::Offline));
        while !matches!(window.event().await, Event::State(State::Online)) {}
        let id = window.send(send());
        assert_eq!(window.answer(recording).await, Ok(Answer::Done));
        assert!(window.answer(id).await.is_ok());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_recording_does_not_wait_for_a_slow_connection() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    fake.world.borrow_mut().slow = Some(("list", Duration::from_mins(1)));
    with(&fake, &Computer::with_secrets(), async |window| {
        assert_eq!(window.event().await, Event::State(State::Connecting));
        let recording = window.send(Call::Record);
        while !matches!(window.event().await, Event::Progress { done: 1000, .. }) {}
        window.send(Call::Cancel { id: recording });
        assert_eq!(window.answer(recording).await, Err(Problem::Canceled));
        // A request that has not started yet can be canceled too.
        let save = window.send(Call::Save { chat: ANNA, message: FILE });
        window.send(Call::Cancel { id: save });
        assert_eq!(window.answer(save).await, Err(Problem::Canceled));
        assert_eq!(fake.calls(), [""; 0]);
        let states = window.events.iter().filter(|event| matches!(event, Event::State(_)));
        assert_eq!(states.collect::<Vec<_>>(), [&Event::State(State::Online)]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_message_after_its_upload_is_not_canceled() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    fake.world.borrow_mut().slow = Some(("send_file", Duration::from_secs(20)));
    let computer = Computer::with_secrets();
    computer.selected.borrow_mut().insert(PLAN, vec![7; 2500]);
    with(&fake, &computer, async |window| {
        window.start().await;
        let (file, text) = (plan(window), String::new());
        let id = window.send(Call::SendFile {
            chat: ANNA,
            file,
            form: Form::File,
            text,
            original: None,
        });
        sleep(Duration::from_secs(5)).await;
        window.send(Call::Cancel { id });
        assert!(matches!(window.answer(id).await, Ok(Answer::Sent(Some(_)))));
        assert_eq!(fake.calls(), ["send the file plan.pdf to 1: "]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_recording_is_kept_when_the_microphone_fails() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    let computer = Computer::with_secrets();
    with(&fake, &computer, async |window| {
        window.start().await;
        let recording = window.send(Call::Record);
        while !matches!(window.event().await, Event::Progress { done: 3000, .. }) {}
        computer.sound_error.set(Some("The microphone is gone"));
        let reason = "The microphone is gone".into();
        assert_eq!(window.answer(recording).await, Ok(Answer::Stopped { reason }));
        assert!(
            window.call(Call::SendVoice { chat: ANNA, recording, original: None }).await.is_ok()
        );
        assert_eq!(fake.calls(), ["send the voice message voice.ogg to 1: "]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_text_waits_for_the_parts_of_an_upload() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    fake.world.borrow_mut().slow = Some(("send", Duration::from_mins(1)));
    with(&fake, &Computer::with_secrets(), async |window| {
        window.start().await;
        let send = Call::Send { chat: ANNA, text: "one".into(), original: None };
        assert!(matches!(window.call(send).await, Ok(Answer::Sent(Some(_)))));
    })
    .await;
}
