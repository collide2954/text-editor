#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::cell::Cell;
use std::sync::Arc;
use std::time::Duration;

use shared::{Fake, Memory, NewsSender, anna, clock, dialog, from, offline};
use text_editor_telegram::telegram::{Dialog, Failure, News};
use text_editor_telegram::{Kept, LONGEST_TEXT, PAGE, serve};
use text_editor_telegram_protocol::{
    Answer, Call, Chat, ChatId, Event, FromTelegram, MessageId, Problem, Reply, Request, State,
    VERSION,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, timeout};

const ANNA: ChatId = ChatId(1);

/// The window at the other end.
struct Window {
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

    /// The next message, or a failed test when the program has nothing to say for a day.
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

    /// Greets the program and waits for the first list.
    async fn start(&mut self) {
        let version = VERSION;
        assert_eq!(self.call(Call::Hello { version }).await, Ok(Answer::Hello { version }));
        assert_eq!(self.event().await, Event::State(State::Connecting));
        assert_eq!(self.event().await, Event::State(State::Online));
        assert!(matches!(self.event().await, Event::Chats(_)));
    }

    /// Closes the connection and takes what the program still says.
    async fn close(&mut self) -> Vec<FromTelegram> {
        self.calls = None;
        let mut rest = Vec::new();
        while let Some(message) = self.next().await {
            rest.push(message);
        }
        rest
    }
}

/// Runs the program beside a window. Both have to end.
async fn with(fake: &Fake, vault: &Arc<Memory>, test: impl AsyncFnOnce(&mut Window)) {
    let (calls, requests) = unbounded_channel();
    let (sender, heard) = unbounded_channel();
    let mut window = Window { calls: Some(calls), heard, events: Vec::new(), next: Cell::new(1) };
    let clock = clock();
    let program = async {
        let tell = move |message| sender.send(message).unwrap();
        serve(fake, vault, &clock, requests, tell).await;
    };
    let test = async {
        test(&mut window).await;
        window.close().await;
    };
    tokio::join!(program, test);
}

fn message(news: &NewsSender, id: i32) {
    news.send(Ok(News::Message { chat: ANNA, message: from("Anna", id) })).unwrap();
}

fn texts(answer: Result<Answer, Problem>) -> (Vec<String>, bool) {
    let Ok(Answer::Messages { messages, is_start }) = answer else { panic!("{answer:?}") };
    (messages.into_iter().map(|message| message.text).collect(), is_start)
}

#[tokio::test(start_paused = true)]
async fn the_window_greets_first_and_with_the_right_version() {
    let (fake, _news) = Fake::new(vec![]);
    with(&fake, &Memory::full(), async |window| {
        assert_eq!(window.call(Call::SignOut).await, Err(Problem::NoHello));
        let old = Call::Hello { version: VERSION + 1 };
        assert_eq!(window.call(old).await, Err(Problem::Version { program: VERSION }));
        window.start().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn without_a_session_the_program_says_why_and_ends() {
    let (fake, _news) = Fake::new(vec![]);
    let ends_with = async |vault: Arc<Memory>, state: State| {
        with(&fake, &vault, async |window| {
            window.call(Call::Hello { version: VERSION }).await.unwrap();
            assert_eq!(window.event().await, Event::State(State::Connecting));
            assert_eq!(window.event().await, Event::State(state));
            assert_eq!(window.next().await, None);
        })
        .await;
    };
    ends_with(Arc::default(), State::SignedOut).await;
    let closed = Memory { error: Some("The store is closed"), ..Memory::default() };
    ends_with(closed.into(), State::Failed("The store is closed".into())).await;
    let damaged = Memory { kept: Kept::Damaged.into(), ..Memory::default() };
    let failed = State::Failed("The entry in the store is damaged. Sign in again".into());
    ends_with(damaged.into(), failed).await;
    fake.fail("connect", Failure::SignedOut);
    ends_with(Memory::full(), State::SignedOut).await;
}

#[tokio::test(start_paused = true)]
async fn a_chat_comes_page_by_page() {
    let (fake, _news) = Fake::new(vec![anna(70)]);
    let all = (1..=70).map(|id| from("Anna", id)).collect();
    fake.world.borrow_mut().messages.insert(ANNA, all);
    with(&fake, &Memory::full(), async |window| {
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
async fn a_new_message_reaches_the_window_with_a_new_count() {
    let (fake, news) = Fake::new(vec![dialog(2, "Ben", 9), anna(5)]);
    with(&fake, &Memory::full(), async |window| {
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
    with(&fake, &Memory::full(), async |window| {
        window.start().await;
        let send = |text: &str| window.send(Call::Send { chat: ANNA, text: text.into() });
        let ids = ["one", "two", "three"].map(send);
        for id in ids {
            assert!(matches!(window.answer(id).await, Ok(Answer::Sent(Some(_)))));
        }
        assert_eq!(fake.calls(), ["send to 1: one", "send to 1: two", "send to 1: three"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_text_that_telegram_would_refuse_does_not_go_out() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    with(&fake, &Memory::full(), async |window| {
        window.start().await;
        let send = |text: String| Call::Send { chat: ANNA, text };
        // Each of these signs is two units.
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
    with(&fake, &Memory::full(), async |window| {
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
    with(&fake, &Memory::full(), async |window| {
        window.start().await;
        let send = |text: &str| Call::Send { chat: ANNA, text: text.into() };
        assert_eq!(window.call(send("one")).await, Err(Problem::Unsure));
        assert!(matches!(window.event().await, Event::State(State::Offline(_))));
        // Now it is clear that nothing goes out.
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
    with(&fake, &Memory::full(), async |window| {
        window.call(Call::Hello { version: VERSION }).await.unwrap();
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
    with(&fake, &Memory::full(), async |window| {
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
    with(&fake, &Memory::full(), async |window| {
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
    with(&fake, &Memory::full(), async |window| {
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
async fn a_session_that_another_device_ended_ends_the_program() {
    let (fake, news) = Fake::new(vec![anna(5)]);
    let vault = Memory::full();
    with(&fake, &vault, async |window| {
        window.start().await;
        news.send(Err(Failure::SignedOut)).unwrap();
        assert_eq!(window.event().await, Event::State(State::SignedOut));
        assert_eq!(window.next().await, None);
    })
    .await;
    assert!(vault.has_secrets(), "the next sign-in needs the identity");
}

#[tokio::test(start_paused = true)]
async fn one_command_signs_out() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    let vault = Memory::full();
    fake.fail("sign_out", Failure::Refused("Not now".into()));
    with(&fake, &vault, async |window| {
        window.start().await;
        assert_eq!(window.call(Call::SignOut).await, Err(Problem::Refused("Not now".into())));
        assert!(vault.has_secrets());
        assert_eq!(window.call(Call::SignOut).await, Ok(Answer::Done));
        assert!(!vault.has_secrets());
        assert_eq!(window.event().await, Event::State(State::SignedOut));
        assert_eq!(window.next().await, None);
    })
    .await;
    assert_eq!(fake.calls(), ["sign out"]);
}

#[tokio::test(start_paused = true)]
async fn a_message_still_goes_out_when_the_window_closes() {
    let (fake, _news) = Fake::new(vec![anna(5)]);
    with(&fake, &Memory::full(), async |window| {
        window.start().await;
        window.send(Call::Send { chat: ANNA, text: "bye".into() });
        assert_eq!(window.close().await.len(), 2);
    })
    .await;
    assert_eq!(fake.calls(), ["send to 1: bye"]);
}
