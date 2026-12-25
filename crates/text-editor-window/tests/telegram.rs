//! The chats of Telegram, against a list of calls in place of the program for it.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use proptest::prelude::*;
use session::Session;
use text_editor_telegram_protocol::{
    Answer, Call, Chat, ChatId, ChatKind, Content, Event, FromTelegram, Message, MessageId,
    Problem, Reply, Request, State, Time, VERSION,
};
use text_editor_window::{Command, Effect, Row, TelegramJob, Tone};

const ANNA: ChatId = ChatId(1);
const TEAM: ChatId = ChatId(-2);

fn message(id: i32, sender: &str, text: &str) -> Message {
    let time = Time { day: "Friday, 25 December 2026".into(), clock: "18:02".into() };
    let (is_own, content) = (sender.is_empty(), Content::Text);
    Message { id: MessageId(id), sender: sender.into(), is_own, time, content, text: text.into() }
}

/// Messages of Anna with numbers for words.
fn messages(ids: std::ops::RangeInclusive<i32>) -> Vec<Message> {
    ids.map(|id| message(id, "Anna", &format!("number {id}"))).collect()
}

fn chats(unread: u32) -> Vec<Chat> {
    let anna = Chat {
        id: ANNA,
        name: "Anna".into(),
        kind: ChatKind::Person,
        unread,
        is_muted: false,
        when: "18:02".into(),
        last: Some(message(9, "Anna", "Are you coming?")),
    };
    let team = Chat {
        id: TEAM,
        name: "Team".into(),
        kind: ChatKind::Group,
        unread: 12,
        is_muted: true,
        when: "24 Dec".into(),
        last: Some(message(4, "Ben", "I pushed\nthe fix")),
    };
    vec![anna, team]
}

/// An editor with a window of 60 cells and 12 rows for the text.
struct Telegram {
    session: Session,
}

impl Telegram {
    /// Runs the command and lets the program answer.
    fn new(unread: u32) -> Self {
        let mut session = Session::with("text");
        let effects = session.editor.set_size(12, 60);
        session.take(effects);
        let mut telegram = Self { session };
        telegram.press("M-x t e l e g r a m RET");
        assert_eq!(telegram.session.effects.remove(0), Effect::Telegram(TelegramJob::Start));
        telegram.answer(Ok(Answer::Hello { version: VERSION }));
        telegram.tell(Event::State(State::Connecting));
        telegram.tell(Event::State(State::Online));
        telegram.tell(Event::Chats(chats(unread)));
        telegram
    }

    /// Opens the chat with Anna, who has written messages with these numbers.
    fn with(unread: u32, ids: std::ops::RangeInclusive<i32>) -> Self {
        let mut telegram = Self::new(unread);
        telegram.press("RET");
        let is_start = *ids.start() == 1;
        telegram.answer(Ok(Answer::Messages { messages: messages(ids), is_start }));
        telegram
    }

    /// Presses the keys, and draws the window after each one as the program does.
    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.session.press(key);
            self.draw();
        }
    }

    fn draw(&mut self) -> Vec<Row> {
        let rows = self.session.editor.screen(12, 54).rows;
        let effects = self.session.editor.after_screen();
        self.session.take(effects);
        rows
    }

    fn hear(&mut self, message: FromTelegram) {
        let effects = self.session.editor.hear_telegram(message);
        self.session.take(effects);
        self.draw();
    }

    fn tell(&mut self, event: Event) {
        self.hear(FromTelegram::Event(event));
    }

    fn requests(&self) -> Vec<&Request> {
        let request = |effect| match effect {
            &Effect::Telegram(TelegramJob::Send(ref request)) => Some(request),
            _ => None,
        };
        self.session.effects.iter().filter_map(request).collect()
    }

    /// The calls since the last answer.
    fn calls(&self) -> Vec<Call> {
        self.requests().into_iter().map(|request| request.call.clone()).collect()
    }

    /// Answers the last call that has an answer.
    fn answer(&mut self, result: Result<Answer, Problem>) {
        let requests = self.requests();
        let mut last = requests.iter().rev();
        let id = last.find(|request| !matches!(request.call, Call::Seen { .. })).unwrap().id;
        self.session.effects.clear();
        self.hear(FromTelegram::Reply(Reply { id, result }));
    }

    fn lines(&mut self) -> Vec<String> {
        self.draw().iter().map(line).collect()
    }

    fn message(&self) -> &str {
        self.session.editor.message()
    }

    fn name(&self) -> &str {
        self.session.editor.name()
    }

    fn mode(&mut self) -> String {
        self.session.editor.screen(12, 54).mode.to_string()
    }
}

/// A row as one text, with its parts in their cells.
fn line(row: &Row) -> String {
    let parts = row.parts.iter().map(|part| (part.cell, &part.text));
    let mut parts: Vec<_> =
        row.pieces.iter().map(|piece| (piece.cell, &piece.text)).chain(parts).collect();
    parts.sort();
    let mut line = String::new();
    for (cell, text) in parts {
        assert!(line.chars().count() <= cell, "{row:?}");
        line = format!("{line:cell$}{text}");
    }
    line
}

#[test]
fn the_chats_are_listed_with_their_new_and_last_messages() {
    let mut telegram = Telegram::new(3);
    let lines =
        ["    3  Anna  18:02   Are you coming?", "   12  Team  24 Dec  Ben: I pushed the fix"];
    assert_eq!(telegram.lines(), lines);
    let rows = telegram.draw();
    let tones = |row: &Row| row.pieces.iter().map(|piece| piece.tone).collect::<Vec<_>>();
    assert_eq!(tones(&rows[0]), [Tone::New, Tone::Plain, Tone::Quiet, Tone::Quiet]);
    assert_eq!(tones(&rows[1]), [Tone::Quiet; 4], "a muted chat stays in the background");
    assert_eq!(rows[0].cursors, [7]);
    assert_eq!(telegram.mode(), "U:%%-  *chats*  All  (Telegram)  Telegram:1");
    telegram.press("x");
    assert_eq!(telegram.message(), "x has no command here");
    telegram.press("q");
    assert_eq!(telegram.name(), "a.rs");
    assert!(telegram.mode().ends_with("Telegram:1"), "each mode line has the count");
}

#[test]
fn the_cursor_stays_on_its_chat_when_the_order_changes() {
    let mut telegram = Telegram::new(0);
    telegram.press("n");
    let mut other = chats(0);
    other.reverse();
    telegram.tell(Event::Chats(other));
    assert_eq!(telegram.draw()[0].cursors, [7]);
    telegram.press("RET");
    assert_eq!(telegram.calls().last().unwrap(), &Call::Read { chat: TEAM, before: None });
}

#[test]
fn a_text_goes_out_from_the_end_of_the_chat() {
    let mut telegram = Telegram::with(0, 1..=2);
    let lines =
        ["Friday, 25 December 2026", "18:02  Anna  number 1", "18:02        number 2", "> "];
    assert_eq!(telegram.lines(), lines);
    assert_eq!(telegram.draw()[3].cursors, [2]);
    // The cursor can go into the messages, and a letter brings it back.
    telegram.press("up up h i S-RET y o u RET");
    let text = "hi\nyou";
    assert_eq!(telegram.calls(), [Call::Send { chat: ANNA, text: text.into() }]);
    let lines = ["...    You   hi", "             you", "> "];
    assert_eq!(telegram.lines()[3..], lines);
    telegram.press("o k RET");
    assert_eq!(telegram.message(), "The last message is still on its way");
    telegram.answer(Ok(Answer::Sent(Some(message(3, "", text)))));
    let lines = ["18:02  You   hi", "             you", "> ok"];
    assert_eq!(telegram.lines()[3..], lines);
}

#[test]
fn a_text_that_did_not_arrive_comes_back() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("RET");
    assert_eq!(telegram.message(), "The message is empty");
    telegram.press("h i RET y o u");
    telegram.answer(Err(Problem::Refused("You cannot write in this chat".into())));
    assert_eq!(telegram.message(), "You cannot write in this chat");
    assert_eq!(telegram.lines()[2..], ["> hi", "  you"]);
    telegram.tell(Event::State(State::Offline("the cable is out".into())));
    telegram.press("RET");
    assert_eq!(telegram.message(), "There is no connection to Telegram");
    assert_eq!(telegram.lines()[2..], ["> hi", "  you"]);
    assert_eq!(telegram.mode(), "U:---  Anna  All  (Telegram, offline)");
}

#[test]
fn a_text_that_is_not_sent_is_not_lost_without_a_question() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("h i C-x k");
    let bottom = telegram.session.editor.screen(12, 54).bottom;
    assert_eq!(bottom, "The message in Anna is not sent. Drop it (d) or stay (n)? ");
    telegram.press("n C-x C-c");
    assert!(!telegram.session.effects.contains(&Effect::Quit));
    telegram.press("n");
    assert_eq!(telegram.lines()[2], "> hi");
    telegram.press("C-x k d");
    assert_eq!(telegram.name(), "*chats*");
    telegram.press("C-x C-c");
    assert!(telegram.session.effects.contains(&Effect::Quit));
}

#[test]
fn no_key_changes_the_messages() {
    let mut telegram = Telegram::with(0, 1..=2);
    let text = telegram.session.text();
    for keys in ["DEL", "up C-w", "C-k", "C-d", "M-DEL", "C-x h C-w", "TAB", "C-z"] {
        telegram.press(keys);
        assert_eq!(telegram.session.text(), text, "{keys}");
    }
}

#[test]
fn no_command_changes_the_messages_or_the_list() {
    for command in Command::ALL {
        for mut telegram in [Telegram::new(3), Telegram::with(0, 1..=2)] {
            let (name, text) = (telegram.name().to_owned(), telegram.session.text());
            telegram.press("C-SPC up");
            let effects = telegram.session.editor.run(*command);
            telegram.session.take(effects);
            telegram.draw();
            if telegram.name() == name {
                assert!(telegram.session.text().starts_with(&text), "{command:?} in {name}");
            }
        }
    }
}

#[test]
fn a_message_counts_as_read_when_the_window_shows_it() {
    let seen = |message| Call::Seen { chat: ANNA, message: MessageId(message) };
    let mut telegram = Telegram::with(2, 1..=3);
    assert_eq!(telegram.calls(), [seen(3)]);
    telegram.draw();
    assert_eq!(telegram.calls().len(), 1, "once is enough");
    telegram.tell(Event::Chats(chats(0)));

    telegram.session.effects.clear();
    telegram.session.editor.set_focus(false);
    telegram.tell(Event::Message { chat: ANNA, message: message(4, "Anna", "still there?") });
    telegram.tell(Event::Chats(chats(1)));
    assert_eq!(telegram.calls(), [], "the user works in another window");
    telegram.session.editor.set_focus(true);
    telegram.draw();
    assert_eq!(telegram.calls(), [seen(4)]);

    telegram.session.effects.clear();
    telegram.press("C-x b RET");
    telegram.tell(Event::Message { chat: ANNA, message: message(5, "Anna", "hello?") });
    assert_eq!(telegram.calls(), [], "the chat is not on the screen");
}

#[test]
fn a_chat_opens_at_its_first_new_message() {
    let mut telegram = Telegram::with(30, 21..=60);
    let lines = telegram.lines();
    assert_eq!(lines[0], "New messages");
    assert_eq!(lines[1], "18:02  Anna  number 31");
    assert_eq!(telegram.calls(), [Call::Seen { chat: ANNA, message: MessageId(41) }]);
    telegram.press("C-v C-v");
    let last = telegram.calls().pop().unwrap();
    assert!(matches!(last, Call::Seen { message, .. } if message > MessageId(41)), "{last:?}");
    telegram.press("a");
    assert_eq!(telegram.lines().last().unwrap(), "> a");
    assert_eq!(telegram.calls().last(), Some(&Call::Seen { chat: ANNA, message: MessageId(60) }));
}

#[test]
fn an_open_chat_goes_to_its_first_new_message_as_well() {
    let mut telegram = Telegram::with(0, 1..=2);
    telegram.press("C-x b RET");
    for id in 3..=30 {
        let text = format!("number {id}");
        telegram.tell(Event::Message { chat: ANNA, message: message(id, "Anna", &text) });
    }
    telegram.tell(Event::Chats(chats(28)));
    telegram.press("M-x t e l e g r a m RET RET");
    assert_eq!(telegram.lines()[..2], ["New messages", "18:02  Anna  number 3"]);
}

#[test]
fn all_new_messages_are_read_before_the_chat_opens_at_the_first() {
    let mut telegram = Telegram::with(60, 41..=80);
    let before = Some(MessageId(41));
    assert!(telegram.calls().contains(&Call::Read { chat: ANNA, before }));
    telegram.answer(Ok(Answer::Messages { messages: messages(1..=40), is_start: true }));
    assert_eq!(telegram.lines()[1], "18:02  Anna  number 21");
}

#[test]
fn earlier_messages_come_when_the_first_one_is_on_the_screen() {
    let mut telegram = Telegram::with(0, 41..=80);
    assert_eq!(telegram.calls(), []);
    telegram.press("M-<");
    let before = Some(MessageId(41));
    assert_eq!(telegram.calls(), [Call::Read { chat: ANNA, before }]);
    assert_eq!(telegram.lines()[1], "18:02  Anna  number 41");
    telegram.answer(Ok(Answer::Messages { messages: messages(1..=40), is_start: true }));
    assert_eq!(telegram.lines()[1], "18:02        number 41", "the text stays where it is");
    telegram.press("M-<");
    assert_eq!(telegram.calls(), [], "nothing is before the start");
}

#[test]
fn a_chat_is_read_again_after_a_time_without_a_connection() {
    let mut telegram = Telegram::with(0, 1..=2);
    telegram.tell(Event::Outdated { chat: ANNA });
    telegram.answer(Ok(Answer::Messages { messages: messages(8..=9), is_start: false }));
    let lines =
        ["Friday, 25 December 2026", "18:02  Anna  number 8", "18:02        number 9", "> "];
    assert_eq!(telegram.lines(), lines);
    telegram.tell(Event::Deleted { chat: ANNA, messages: vec![MessageId(8)] });
    assert_eq!(telegram.lines()[1], "18:02  Anna  number 9");
}

#[test]
fn a_new_width_breaks_the_lines_anew() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("o k");
    let text = "a sentence that is longer than the window with its sixty cells";
    telegram.tell(Event::Message { chat: ANNA, message: message(2, "Anna", text) });
    assert_eq!(telegram.lines().len(), 5);
    let effects = telegram.session.editor.set_size(12, 90);
    telegram.session.take(effects);
    let lines = telegram.lines();
    assert_eq!(lines[2], format!("18:02        {text}"));
    assert_eq!(lines[3], "> ok");
}

#[test]
fn a_sign_out_asks_first_and_closes_the_chats() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("M-x t e l e g r a m - s i g n - o u t RET n");
    assert_eq!(telegram.calls(), []);
    telegram.press("M-x t e l e g r a m - s i g n - o u t RET y");
    assert_eq!(telegram.calls(), [Call::SignOut]);
    telegram.answer(Ok(Answer::Done));
    telegram.tell(Event::State(State::SignedOut));
    telegram.session.editor.lose_telegram("The program for Telegram has ended");
    assert_eq!(telegram.name(), "*chats*");
    assert_eq!(telegram.message(), "You are signed out of Telegram");
    assert!(!telegram.session.text().contains("number 1"));
    let lines = telegram.lines();
    assert!(lines.iter().any(|line| line == "text-editor-telegram sign-in"), "{lines:?}");
    assert!(telegram.session.text().lines().all(|line| line.len() < 54), "no line is cut");
    telegram.press("M-x t e l e g r a m RET");
    assert!(telegram.session.effects.contains(&Effect::Telegram(TelegramJob::Start)));
}

#[test]
fn the_end_of_the_program_has_a_reason() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("h i RET");
    telegram.session.editor.lose_telegram("The program for Telegram has ended");
    assert_eq!(telegram.lines()[2..], ["> hi"], "nobody knows whether it has arrived");
    assert_eq!(telegram.message(), "The program for Telegram has ended");
    telegram.press("C-x k d");
    assert_eq!(telegram.name(), "*chats*");
}

/// One thing that can happen while a chat is open.
#[derive(Clone, Debug)]
enum Step {
    Key(&'static str),
    Hear(i32, String),
    Delete(i32),
    Outdated,
    Answer,
    Unread(u32),
    Size(usize, usize),
    Focus(bool),
}

fn step() -> impl Strategy<Value = Step> {
    let keys = [
        "a",
        "SPC",
        "RET",
        "S-RET",
        "DEL",
        "C-w",
        "C-y",
        "C-/",
        "C-SPC",
        "up",
        "down",
        "left",
        "C-v",
        "M-v",
        "M-<",
        "M->",
        "C-S-up",
        "C-x h",
        "C-k",
        "C-x b RET",
        "C-g",
    ];
    prop_oneof![
        6 => prop::sample::select(keys.to_vec()).prop_map(Step::Key),
        2 => (1..60, "[a-z\u{6f22}\u{e9} \n]{0,90}").prop_map(|(id, text)| Step::Hear(id, text)),
        1 => (1..60).prop_map(Step::Delete),
        1 => Just(Step::Outdated),
        3 => Just(Step::Answer),
        1 => (0_u32..40).prop_map(Step::Unread),
        1 => (1_usize..30, 1_usize..90).prop_map(|(rows, width)| Step::Size(rows, width)),
        1 => any::<bool>().prop_map(Step::Focus),
    ]
}

/// The answer that Telegram gives to a call.
fn reply(request: &Request) -> Option<FromTelegram> {
    let answer = match &request.call {
        Call::Read { before, .. } => {
            let end = before.map_or(40, |before| before.0 - 1);
            let start = (end - 15).max(1);
            Answer::Messages { messages: messages(start..=end), is_start: start == 1 }
        }
        Call::Send { text, .. } => Answer::Sent(Some(message(70, "", text))),
        _ => return None,
    };
    Some(FromTelegram::Reply(Reply { id: request.id, result: Ok(answer) }))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn a_chat_stays_whole_whatever_happens(steps in prop::collection::vec(step(), 1..60)) {
        let mut telegram = Telegram::with(3, 25..=40);
        let (mut rows, mut width) = (12, 60);
        for step in steps {
            let editor = &mut telegram.session.editor;
            let effects = match step {
                Step::Key(keys) => {
                    telegram.press(keys);
                    Vec::new()
                }
                Step::Hear(id, text) => {
                    let message = message(id, if id % 5 == 0 { "" } else { "Ben" }, &text);
                    let event = Event::Message { chat: ANNA, message };
                    editor.hear_telegram(FromTelegram::Event(event))
                }
                Step::Delete(id) => {
                    let event = Event::Deleted { chat: ANNA, messages: vec![MessageId(id)] };
                    editor.hear_telegram(FromTelegram::Event(event))
                }
                Step::Outdated => {
                    editor.hear_telegram(FromTelegram::Event(Event::Outdated { chat: ANNA }))
                }
                Step::Unread(count) => {
                    editor.hear_telegram(FromTelegram::Event(Event::Chats(chats(count))))
                }
                Step::Answer => {
                    let answers: Vec<_> =
                        telegram.requests().into_iter().filter_map(reply).collect();
                    telegram.session.effects.clear();
                    let editor = &mut telegram.session.editor;
                    answers.into_iter().flat_map(|answer| editor.hear_telegram(answer)).collect()
                }
                Step::Size(new_rows, new_width) => {
                    (rows, width) = (new_rows, new_width);
                    editor.set_size(rows, width)
                }
                Step::Focus(has_focus) => {
                    editor.set_focus(has_focus);
                    Vec::new()
                }
            };
            telegram.session.take(effects);
            let screen = telegram.session.editor.screen(rows, width.saturating_sub(6).max(1));
            let effects = telegram.session.editor.after_screen();
            telegram.session.take(effects);
            prop_assert!(screen.rows.len() <= rows);
            if telegram.name() != "Anna" {
                continue;
            }
            for row in &screen.rows {
                let last = row.cursors.iter().max();
                prop_assert!(last.is_none_or(|cell| *cell < width), "{row:?} in {width}");
            }
            // The place of the user is after all messages, and no key can write before it.
            let text = telegram.session.text();
            let head = telegram.session.editor.document().selections().primary().head;
            prop_assert!(head <= text.chars().count());
            prop_assert!(text.contains('\n'), "the messages are gone: {text:?}");
        }
    }
}
