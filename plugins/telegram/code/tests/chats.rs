//! Tests of the chats in a real window, with a list of requests instead of the client.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

#[path = "../../../../crates/text-editor-window/tests/session/mod.rs"]
mod session;

use std::rc::Rc;
use std::slice;

use proptest::prelude::*;
use session::Session;
use text_editor_interface::{
    self as interface, Calls, FileId, FromPlugin, Opened, QuestionId, ToPlugin, decode, encode,
};
use text_editor_plugin::Manifest;
use text_editor_protocol::{
    Answer as HostAnswer, Call as HostCall, Event as HostEvent, PluginVersion,
};
use text_editor_window::{Code, Contents, Effect, PluginNews, Row, Tone};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use wasm_plugin_telegram::Chats;
use wasm_plugin_telegram::messages::{
    Answer, Call, Chat, ChatId, ChatKind, Content, Event, FileKind, Form, FromTelegram, Message,
    MessageId, Original, Problem, Question, Reaction, Reply, Request, Secret, State, Time,
};

const ANNA: ChatId = ChatId(1);
const TEAM: ChatId = ChatId(-2);

fn message(id: i32, sender: &str, text: &str) -> Message {
    let time = Time { day: "Friday, 25 December 2026".into(), clock: "18:02".into() };
    let (is_own, content) = (sender.is_empty(), Content::Text);
    Message {
        id: MessageId(id),
        sender: sender.into(),
        is_own,
        time,
        content,
        text: text.into(),
        original: None,
        is_edited: false,
        reactions: Vec::new(),
    }
}

/// Creates messages of Anna with these numbers in their texts.
fn messages(ids: std::ops::RangeInclusive<i32>) -> Vec<Message> {
    ids.map(|id| message(id, "Anna", &format!("number {id}"))).collect()
}

/// Creates a reply of Ben.
fn reply_to(original: i32, id: i32) -> Message {
    let original = Some(Original { id: MessageId(original), quote: String::new() });
    Message { original, ..message(id, "Ben", "Yes") }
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

/// An editor with 12 rows of 60 cells for the text, and the plugin without its client.
struct Telegram {
    session: Session,
    chats: Chats,
    messages: UnboundedReceiver<FromPlugin>,
    /// The queue of the client after its start.
    queue: Option<UnboundedReceiver<Request>>,
    /// The requests since the last reply.
    requests: Vec<Request>,
    /// The question for a file, and the path from the user.
    file: Option<(u32, String)>,
    /// All calls to the editor.
    host: Vec<interface::Call>,
    size: (usize, usize),
}

impl Telegram {
    /// An editor with the plugin, which has not started yet.
    fn installed() -> Self {
        let manifest = include_str!("../../plugin.toml");
        let Manifest { id, name, code, commands, .. } = Manifest::read(manifest).unwrap();
        let version =
            PluginVersion { id: id.clone(), version: "1.0.0".into(), sha256: [0; 32], file: None };
        let code = Code { id, name, rights: code.unwrap().rights, commands };
        let contents = Contents { code: vec![code], ..Contents::default() };
        let (plugins, message) = (vec![version], String::new());
        let mut session = Session::with("text");
        let effects =
            session.editor.hear_plugins(PluginNews::Active { plugins, contents, message });
        session.take(effects);
        let effects = session.editor.set_size(12, 60);
        session.take(effects);
        session.calls.clear();
        let (editor, messages) = unbounded_channel();
        let calls = Rc::new(Calls::new(editor.clone()));
        Self {
            session,
            chats: Chats::new(editor, calls),
            messages,
            queue: None,
            requests: Vec::new(),
            file: None,
            host: Vec::new(),
            size: (12, 60),
        }
    }

    /// Runs the command, which starts the client.
    fn started() -> Self {
        let mut telegram = Self::installed();
        telegram.press("M-x t e l e g r a m RET");
        telegram.tell(Event::State(State::Connecting));
        telegram
    }

    /// Sends the first messages of a client with a session.
    fn new(unread: u32) -> Self {
        let mut telegram = Self::started();
        telegram.tell(Event::State(State::Online));
        telegram.tell(Event::Chats(chats(unread)));
        telegram
    }

    /// Opens the chat with Anna, which has messages with these numbers.
    fn with(unread: u32, ids: std::ops::RangeInclusive<i32>) -> Self {
        let mut telegram = Self::new(unread);
        telegram.press("RET");
        let is_start = *ids.start() == 1;
        telegram.answer(Ok(Answer::Messages { messages: messages(ids), is_start }));
        telegram
    }

    /// Presses the keys, and draws the window after each one.
    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.session.press(key);
            self.settle();
        }
    }

    /// Draws the window, and forwards all messages between it and the plugin until there are no more.
    fn settle(&mut self) -> Vec<Row> {
        loop {
            let rows = self.session.editor.screen(self.size.0, self.size.1 - 6).rows;
            let effects = self.session.editor.after_screen();
            self.session.take(effects);
            if !self.forward() {
                return rows;
            }
        }
    }

    /// Does the work of the host. Returns whether there was a message.
    fn forward(&mut self) -> bool {
        let calls = std::mem::take(&mut self.session.calls);
        let mut is_busy = !calls.is_empty();
        for request in calls {
            match request.call {
                HostCall::StartPlugin { zone, width, .. } => {
                    self.session.reply(request.id, Ok(HostAnswer::Done));
                    self.chats.hear(ToPlugin::Attached { zone, width });
                }
                HostCall::ToPlugin { message, .. } => self.chats.hear(decode(&message).unwrap()),
                HostCall::OpenForPlugin { question, path, .. } => {
                    self.file = Some((question, path));
                }
                _ => {}
            }
        }
        while let Ok(message) = self.messages.try_recv() {
            is_busy = true;
            if let FromPlugin::Call { call, .. } = message {
                self.host.push(call);
                continue;
            }
            let (plugin, message) = ("telegram".into(), encode(&message).unwrap());
            let effects = self.session.editor.hear(HostEvent::FromPlugin { plugin, message });
            self.session.take(effects);
        }
        self.queue = self.chats.start_client().or(self.queue.take());
        while let Some(Ok(request)) = self.queue.as_mut().map(UnboundedReceiver::try_recv) {
            self.requests.push(request);
        }
        is_busy
    }

    fn hear(&mut self, message: FromTelegram) {
        self.chats.receive(message);
        self.settle();
    }

    fn tell(&mut self, event: Event) {
        self.hear(FromTelegram::Event(event));
    }

    /// Records the end of the client.
    fn end(&mut self, reason: &str) {
        self.tell(Event::State(State::Failed(reason.into())));
        self.chats.lose_client();
        self.settle();
    }

    /// Returns the requests since the last reply.
    fn calls(&self) -> Vec<Call> {
        self.requests.iter().map(|request| request.call.clone()).collect()
    }

    /// Returns the ID of the last request that needs a reply.
    fn last(&self) -> u64 {
        let has_reply = |request: &&Request| {
            !matches!(
                request.call,
                Call::Seen { .. } | Call::Watch { .. } | Call::Cancel { .. } | Call::Answer { .. }
            )
        };
        self.requests.iter().rfind(has_reply).unwrap().id
    }

    /// Replies to the last request that needs a reply.
    fn answer(&mut self, result: Result<Answer, Problem>) {
        let id = self.last();
        self.requests.clear();
        self.reply(id, result);
    }

    fn reply(&mut self, id: u64, result: Result<Answer, Problem>) {
        self.hear(FromTelegram::Reply(Reply { id, result }));
    }

    /// Opens the chat with Anna, which has one message with this content.
    fn with_content(content: Content) -> Self {
        let mut telegram = Self::new(0);
        telegram.press("RET");
        let messages = vec![Message { content, ..message(1, "Anna", "") }];
        telegram.answer(Ok(Answer::Messages { messages, is_start: true }));
        telegram
    }

    /// Types a path in the prompt for an attachment, and selects a file with this name.
    fn attach(&mut self, keys: &str, name: &str) {
        self.press(keys);
        self.press("a RET");
        self.select(name, 48_300);
    }

    fn select(&mut self, name: &str, size: u64) {
        let (question, _) = self.file.take().unwrap();
        let file = Opened { file: FileId(7), name: name.into(), size };
        let answer = Some(interface::Answer::File(file));
        self.chats.hear(ToPlugin::Answered { question: QuestionId(question), answer });
        self.settle();
    }

    fn progress(&mut self, id: u64, done: u64, total: Option<u64>) {
        self.tell(Event::Progress { id, done, total });
    }

    fn draw(&mut self) -> Vec<Row> {
        self.settle()
    }

    fn lines(&mut self) -> Vec<String> {
        self.draw().iter().map(line).collect()
    }

    fn message(&self) -> &str {
        self.session.editor.message()
    }

    /// Returns the text of the minibuffer.
    fn bottom(&mut self) -> String {
        self.session.editor.screen(12, 54).bottom
    }

    fn name(&self) -> &str {
        self.session.editor.name()
    }

    fn mode(&mut self) -> String {
        self.session.editor.screen(12, 54).mode.to_string()
    }

    fn resize(&mut self, rows: usize, width: usize) {
        self.size = (rows, width);
        let effects = self.session.editor.set_size(rows, width);
        self.session.take(effects);
        self.settle();
    }

    fn paste(&mut self, text: &str) {
        let effects = self.session.editor.paste(text);
        self.session.take(effects);
        self.settle();
    }

    fn focus(&mut self, has_focus: bool) {
        self.session.editor.set_focus(has_focus);
        self.settle();
    }
}

/// Returns the text of a row, with each part at its cell.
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
    assert_eq!(telegram.mode(), "U:%%-  *telegram*  All  (Telegram)  Telegram:1");
    telegram.press("x");
    assert_eq!(telegram.message(), "x is undefined here");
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
    // The cursor can be in the messages, and a typed character moves it back to the input.
    telegram.press("up up h i S-RET y o u RET");
    let text = "hi\nyou";
    assert_eq!(telegram.calls(), [Call::Send { chat: ANNA, text: text.into(), original: None }]);
    let lines = ["...    You   hi", "             you", "> "];
    assert_eq!(telegram.lines()[3..], lines);
    telegram.press("o k RET");
    assert_eq!(telegram.message(), "The last message is not sent yet");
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
fn a_reply_quotes_its_original_above_the_input() {
    let mut telegram = Telegram::new(0);
    telegram.press("RET");
    let own = message(4, "", "mine");
    let messages = vec![message(2, "Anna", "two"), message(3, "Anna", "three\nlines"), own];
    telegram.answer(Ok(Answer::Messages { messages, is_start: true }));
    let last = |telegram: &mut Telegram| {
        telegram.lines().iter().rev().take(2).rev().cloned().collect::<Vec<_>>()
    };
    // From the input, each repetition goes to an earlier message of another person.
    telegram.press("h i C-c C-r");
    assert_eq!(last(&mut telegram), ["Reply to Anna: three lines", "> hi"]);
    telegram.press("C-c C-r");
    assert_eq!(last(&mut telegram)[0], "Reply to Anna: two");
    telegram.press("C-c C-r");
    assert_eq!(last(&mut telegram)[0], "Reply to Anna: two", "there are no earlier ones");
    telegram.press("C-c C-k");
    assert_eq!(last(&mut telegram), ["18:02  You   mine", "> hi"]);
    telegram.press("C-c C-k");
    assert_eq!(telegram.message(), "There is no reply, attachment, recording or transfer");

    // The message at the cursor can also be one of the user. The next letter goes to the input.
    telegram.press("up C-c C-r !");
    assert_eq!(last(&mut telegram), ["Reply to You: mine", "> hi!"]);
    telegram.press("C-/");
    assert_eq!(last(&mut telegram)[1], "> hi", "only the letter is undone");
    telegram.press("RET");
    let original = Some(MessageId(4));
    assert_eq!(telegram.calls(), [Call::Send { chat: ANNA, text: "hi".into(), original }]);
    let sending = [
        "18:02        three",
        "             lines",
        "18:02  You   mine",
        "...          \u{2502} You: mine",
        "             hi",
        "> ",
    ];
    assert!(telegram.lines().ends_with(&sending.map(str::to_owned)), "{:?}", telegram.lines());

    // A message that did not arrive is a reply again.
    telegram.answer(Err(Problem::Unsure));
    assert_eq!(last(&mut telegram), ["Reply to You: mine", "> hi"]);
    telegram.press("RET");
    let sent = Message { original: original.map(Original::whole), ..message(5, "", "hi") };
    telegram.answer(Ok(Answer::Sent(Some(sent))));
    assert_eq!(last(&mut telegram), ["             hi", "> "]);
}

#[test]
fn the_text_of_a_message_returns_to_the_input_for_an_edit() {
    let mut telegram = Telegram::new(0);
    telegram.press("RET");
    let picture = Content::Picture { size: [4, 3] };
    let messages = vec![
        message(1, "", "one\ntwo"),
        Message { content: picture, ..message(2, "", "a boat") },
        message(3, "Anna", "nice"),
    ];
    telegram.answer(Ok(Answer::Messages { messages, is_start: true }));
    telegram.requests.clear();
    let end = |telegram: &mut Telegram, count: usize| {
        let lines = telegram.lines();
        lines[lines.len() - count..].to_vec()
    };
    // From the input, this is the last message of the user.
    telegram.press("C-c C-e");
    assert_eq!(end(&mut telegram, 2), ["Edit: [Picture] a boat", "> a boat"]);
    for keys in ["C-c C-r", "C-c C-a", "C-c C-v", "C-c C-e"] {
        telegram.press(keys);
        assert_eq!(
            telegram.message(),
            "The edited message is not sent yet. C-c C-k cancels the edit"
        );
    }
    telegram.press("s C-c C-k");
    assert_eq!(end(&mut telegram, 2), ["18:02  Anna  nice", "> "]);

    telegram.press("M-< down C-c C-e ! RET");
    let edit = Call::Edit { chat: ANNA, message: MessageId(1), text: "one\ntwo!".into() };
    assert_eq!(telegram.calls().last(), Some(&edit));
    assert_eq!(end(&mut telegram, 3), ["...    You   one", "             two! (edit)", "> "]);
    telegram.answer(Err(Problem::Refused("This message is too old to change".into())));
    assert_eq!(telegram.message(), "This message is too old to change");
    assert_eq!(end(&mut telegram, 3), ["Edit: one two", "> one", "  two!"]);
    telegram.press("RET");
    telegram.answer(Ok(Answer::Done));
    let message = Message { is_edited: true, ..message(1, "", "one\ntwo!") };
    telegram.tell(Event::Message { chat: ANNA, message });
    assert_eq!(end(&mut telegram, 2), ["18:02  Anna  nice", "> "]);
    assert_eq!(telegram.lines()[2], "             two! (edited)");

    telegram.press("h i C-c C-e");
    assert_eq!(telegram.message(), "The input is not empty");
    telegram.press("DEL DEL up C-c C-e");
    assert_eq!(telegram.message(), "You can change only your own messages");
}

#[test]
fn a_message_is_deleted_after_a_question() {
    let mut telegram = Telegram::new(0);
    telegram.press("RET");
    let messages = vec![message(1, "", "a mistake"), message(2, "Anna", "nice")];
    telegram.answer(Ok(Answer::Messages { messages, is_start: true }));
    for keys in ["C-c C-d", "up C-c C-d"] {
        telegram.press(keys);
        assert_eq!(telegram.message(), "There is no message of yours on this line");
    }
    telegram.press("up C-c C-d");
    let question = "Delete \"a mistake\" for everyone in this chat?";
    assert!(telegram.bottom().starts_with(question), "{}", telegram.bottom());
    telegram.press("n");
    assert_eq!(telegram.calls(), []);
    telegram.press("C-c C-d y");
    assert_eq!(telegram.calls(), [Call::Delete { chat: ANNA, message: MessageId(1) }]);
    telegram.answer(Ok(Answer::Done));
    telegram.tell(Event::Deleted { chat: ANNA, messages: vec![MessageId(1)] });
    assert_eq!(telegram.lines()[1], "18:02  Anna  nice");
}

#[test]
fn a_file_can_be_a_reply() {
    let mut telegram = Telegram::with(0, 1..=2);
    telegram.press("C-c C-r");
    telegram.attach("C-c C-f", "plan.pdf");
    let lines = telegram.lines();
    let end = ["Reply to Anna: number 2", "Attachment: [File plan.pdf, 47k]", "> "];
    assert!(lines.ends_with(&end.map(str::to_owned)), "{lines:?}");
    // The first cancellation is for the attachment.
    telegram.press("C-c C-k");
    let lines = telegram.lines();
    assert!(lines.ends_with(&["Reply to Anna: number 2".into(), "> ".into()]), "{lines:?}");
    telegram.attach("C-c C-f", "plan.pdf");
    telegram.press("RET");
    let original = Some(MessageId(2));
    let calls = telegram.calls();
    let is_reply =
        |call: &Call| matches!(call, Call::SendFile { original: to, .. } if *to == original);
    assert!(calls.last().is_some_and(is_reply), "{calls:?}");
    telegram.answer(Err(Problem::Canceled));
    telegram.press("up up C-c C-k");
    let lines = telegram.lines();
    let end = ["Attachment: [File plan.pdf, 47k]", "> "];
    assert!(lines.ends_with(&end.map(str::to_owned)), "at the reply: {lines:?}");
}

#[test]
fn a_reaction_is_found_by_its_name() {
    let mut telegram = Telegram::with(0, 1..=2);
    telegram.press("C-c !");
    assert_eq!(telegram.bottom(), "React to \"number 2\": ");
    telegram.press("t h u m b s SPC u p RET");
    let react = |message, emoji: Option<&str>| {
        let (message, emoji) = (MessageId(message), emoji.map(str::to_owned));
        [Call::React { chat: ANNA, message, emoji }]
    };
    assert_eq!(telegram.calls(), react(2, Some("\u{1f44d}")));
    telegram.answer(Ok(Answer::Done));
    let reactions = vec![Reaction { emoji: "\u{1f44d}".into(), count: 1, is_own: true }];
    telegram.tell(Event::Reactions { chat: ANNA, message: MessageId(2), reactions });

    // The first choice is the present reaction, and it removes this one.
    let watch = Call::Watch { chat: ANNA, messages: vec![MessageId(2)] };
    assert_eq!(telegram.calls().last(), Some(&watch));
    telegram.requests.clear();
    telegram.press("up up C-c ! RET");
    assert_eq!(telegram.calls(), react(2, None));
    telegram.answer(Err(Problem::Refused("This chat does not allow this reaction".into())));
    assert_eq!(telegram.message(), "This chat does not allow this reaction");
    telegram.press("up C-c ! f i r e RET");
    assert_eq!(telegram.calls(), react(1, Some("\u{1f525}")));
    telegram.answer(Ok(Answer::Done));
    telegram.press("C-c ! C-g");
    assert_eq!(telegram.calls(), []);

    telegram.tell(Event::State(State::Offline("the cable is out".into())));
    telegram.press("C-c !");
    assert_eq!(telegram.message(), "There is no connection to Telegram");
}

#[test]
fn the_reactions_to_visible_messages_stay_current() {
    let mut telegram = Telegram::new(0);
    telegram.press("RET");
    let reactions = vec![Reaction { emoji: "a".into(), count: 1, is_own: false }];
    let messages = vec![
        Message { reactions: reactions.clone(), ..message(1, "Anna", "one") },
        // Telegram announces the reactions to a message of the user.
        Message { reactions: reactions.clone(), ..message(2, "", "two") },
        message(3, "Anna", "three"),
    ];
    telegram.answer(Ok(Answer::Messages { messages, is_start: true }));
    let watch = |messages: &[i32]| {
        let messages = messages.iter().map(|id| MessageId(*id)).collect();
        [Call::Watch { chat: ANNA, messages }]
    };
    assert_eq!(telegram.calls().last(), watch(&[1]).last());
    telegram.requests.clear();
    telegram.tell(Event::Reactions { chat: ANNA, message: MessageId(3), reactions });
    assert_eq!(telegram.calls(), watch(&[1, 3]));
    telegram.requests.clear();
    telegram.press("up down");
    assert_eq!(telegram.calls(), []);
    telegram.press("C-x b RET");
    assert_eq!(telegram.calls(), watch(&[]), "the chat is hidden");
}

#[test]
fn an_empty_chat_has_no_message_to_reply_to() {
    let mut telegram = Telegram::new(0);
    telegram.press("RET");
    let notice = Message { content: Content::Notice, ..message(1, "Anna", "joined Telegram") };
    telegram.answer(Ok(Answer::Messages { messages: vec![notice], is_start: true }));
    for keys in ["C-c C-r", "up C-c C-r"] {
        telegram.press(keys);
        assert_eq!(telegram.message(), "There is no message to reply to");
    }
    telegram.press("C-c !");
    assert_eq!(telegram.message(), "There is no message to react to");
}

#[test]
fn a_text_that_is_not_sent_is_not_lost_without_a_question() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("h i C-x k");
    let bottom = telegram.bottom();
    assert_eq!(bottom, "The text in Anna is not sent. Discard it (d) or cancel (n)? ");
    telegram.press("n C-x C-c");
    assert!(!telegram.session.effects.contains(&Effect::Quit));
    telegram.press("n");
    assert_eq!(telegram.lines()[2], "> hi");
    telegram.press("C-x k d");
    assert_eq!(telegram.name(), "*telegram*");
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
fn a_message_counts_as_read_when_the_window_shows_it() {
    let seen = |message| Call::Seen { chat: ANNA, message: MessageId(message) };
    let mut telegram = Telegram::with(2, 1..=3);
    assert_eq!(telegram.calls(), [seen(3)]);
    telegram.draw();
    assert_eq!(telegram.calls().len(), 1, "once is enough");
    telegram.tell(Event::Chats(chats(0)));

    telegram.requests.clear();
    telegram.focus(false);
    telegram.tell(Event::Message { chat: ANNA, message: message(4, "Anna", "still there?") });
    telegram.tell(Event::Chats(chats(1)));
    assert_eq!(telegram.calls(), [], "another window has the focus");
    telegram.focus(true);
    assert_eq!(telegram.calls(), [seen(4)]);

    telegram.requests.clear();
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
    telegram.resize(12, 90);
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
    assert_eq!(telegram.name(), "*telegram*");
    assert_eq!(telegram.message(), "You are signed out of Telegram");
    let lines = ["You are not signed in to Telegram.", "M-x telegram signs in."];
    assert_eq!(telegram.lines(), lines);
    assert_eq!(telegram.calls(), [], "the sign-in starts only on a command");
    telegram.press("M-x t e l e g r a m RET");
    assert_eq!(telegram.calls(), [Call::SignIn]);
}

/// The client of a user who is not signed in, with the first question of the sign-in.
fn signing_in() -> Telegram {
    let mut telegram = Telegram::started();
    telegram.tell(Event::State(State::SignedOut));
    assert_eq!(telegram.calls(), [Call::SignIn]);
    telegram.tell(Event::Note("Create an `api_id`".into()));
    telegram.tell(Event::Question(Question::ApiId));
    telegram
}

#[test]
fn the_window_asks_the_questions_of_the_sign_in() {
    let mut telegram = signing_in();
    assert_eq!(telegram.lines(), ["Sign in to Telegram", "", "Create an `api_id`"]);
    let label = "`api_id` (RET without one opens the web page): ";
    assert_eq!(telegram.bottom(), label);
    telegram.press("RET");
    let page = Effect::Browse("https://my.telegram.org/apps".into());
    assert!(telegram.session.effects.contains(&page));
    assert_eq!(telegram.bottom(), label, "the question stays");
    telegram.press("4 2 RET");
    assert_eq!(telegram.calls()[1..], [Call::Answer { text: Secret("42".into()) }]);
    assert_eq!(telegram.bottom(), "Waiting for Telegram");

    telegram.tell(Event::Question(Question::Phone));
    telegram.press("+ 1 RET");
    assert_eq!(telegram.calls()[2..], [Call::Answer { text: Secret("+1".into()) }]);
    telegram.tell(Event::Question(Question::Code));
    telegram.press("1 RET");
    telegram.tell(Event::Note("This is not correct.".into()));
    telegram.tell(Event::Question(Question::Code));
    assert_eq!(telegram.lines(), ["Sign in to Telegram", "", "This is not correct."]);
    telegram.press("2 RET");
    assert_eq!(telegram.lines()[0], "Sign in to Telegram");
    assert!(!telegram.session.text().contains("not correct"));
    telegram.answer(Ok(Answer::Done));
    assert_eq!(telegram.bottom(), "You are signed in to Telegram");
    telegram.tell(Event::State(State::Connecting));
    telegram.tell(Event::State(State::Online));
    telegram.tell(Event::Chats(chats(0)));
    assert_eq!(telegram.lines().len(), 2);
}

#[test]
fn a_password_is_never_visible() {
    let mut telegram = signing_in();
    telegram.press("4 2 RET");
    telegram.tell(Event::Question(Question::Password { hint: Some("a pet".into()) }));
    let label = "Password (hidden, your hint is \"a pet\"): ";
    telegram.press("c ä t C-b");
    assert_eq!(telegram.bottom(), format!("{label}***"));
    let screen = telegram.session.editor.screen(12, 54);
    assert_eq!(screen.bottom_cursor, Some(label.len() + 2));
    telegram.press("C-a C-k");
    assert_eq!(telegram.bottom(), label);
    let is_copy = |effect: &Effect| matches!(effect, Effect::Copy(_));
    assert!(!telegram.session.effects.iter().any(is_copy), "the clipboard does not get it");
    telegram.paste(" cat ");
    assert_eq!(telegram.bottom(), format!("{label}*****"));
    telegram.press("RET");
    let answer = Call::Answer { text: Secret(" cat ".into()) };
    assert_eq!(telegram.calls().last(), Some(&answer));
}

#[test]
fn a_canceled_sign_in_starts_again_with_the_command() {
    let mut telegram = signing_in();
    let id = telegram.last();
    telegram.press("4 C-g");
    assert_eq!(telegram.calls()[1..], [Call::Cancel { id }]);
    telegram.answer(Err(Problem::Canceled));
    assert_eq!(telegram.lines()[0], "You are not signed in to Telegram.");
    telegram.press("M-x t e l e g r a m RET");
    assert_eq!(telegram.calls(), [Call::SignIn]);

    telegram.tell(Event::Question(Question::Code));
    telegram.answer(Err(Problem::System("You are not signed in".into())));
    assert_eq!(telegram.bottom(), "You are not signed in", "the prompt has closed");
}

#[test]
fn a_question_of_the_sign_in_waits_for_the_open_prompt() {
    let mut telegram = Telegram::started();
    telegram.tell(Event::State(State::SignedOut));
    telegram.press("C-x C-f a");
    telegram.tell(Event::Question(Question::ApiId));
    assert!(telegram.bottom().ends_with('a'), "{}", telegram.bottom());
    telegram.press("C-g");
    assert!(telegram.bottom().starts_with("`api_id`"));
    assert_eq!(telegram.calls(), [Call::SignIn]);
    telegram.end("The keyring is locked");
    assert_eq!(telegram.bottom(), "The keyring is locked");
}

#[test]
fn the_end_of_the_program_has_a_reason() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("h i RET");
    telegram.end("The keyring is locked");
    assert_eq!(telegram.lines()[2..], ["> hi"], "the message may not be sent");
    assert!(telegram.message().starts_with("Telegram did not respond"));
    telegram.press("C-x k d");
    assert_eq!(telegram.name(), "*telegram*");

    let mut telegram = Telegram::with(0, 1..=1);
    telegram.end("The keyring is locked");
    assert_eq!(telegram.message(), "The keyring is locked");
}

#[test]
fn a_picture_is_requested_when_it_is_visible() {
    let mut telegram = Telegram::with_content(Content::Picture { size: [168, 60] });
    let message = MessageId(1);
    // The size is for a screen with a scale factor of 2.
    let request = Call::Picture { chat: ANNA, message, size: [336, 120] };
    assert_eq!(telegram.calls(), slice::from_ref(&request));
    let lines = ["Friday, 25 December 2026", "18:02  Anna  [Picture]", "", "", "> "];
    assert_eq!(telegram.lines(), lines);
    telegram.answer(Err(Problem::Offline));
    assert_eq!(telegram.calls(), [], "the request waits for the connection");
    telegram.tell(Event::State(State::Online));
    assert_eq!(telegram.calls(), [request]);

    telegram.answer(Ok(Answer::Picture { size: [2, 1], pixels: vec![9; 8] }));
    assert_eq!(telegram.calls(), []);
    assert_eq!(telegram.lines(), ["Friday, 25 December 2026", "18:02  Anna", "", "", "> "]);
    let rows = telegram.draw();
    let picture = |row: &Row| row.picture.as_ref().map(|part| (part.cell, part.area, part.row));
    let parts: Vec<_> = rows.iter().map(picture).collect();
    let part = |row| Some((13, [20, 3], row));
    assert_eq!(parts, [None, part(0), part(1), part(2), None]);
}

#[test]
fn a_picture_that_cannot_be_shown_has_a_reason() {
    let mut telegram = Telegram::with_content(Content::Picture { size: [168, 60] });
    telegram.answer(Err(Problem::Refused("The picture is damaged".into())));
    assert_eq!(telegram.lines()[1], "18:02  Anna  [Picture: The picture is damaged]");
    assert_eq!(telegram.lines().len(), 3);
    assert_eq!(telegram.calls(), []);
}

#[test]
fn enter_saves_the_file_at_the_cursor() {
    let content = Content::File { kind: FileKind::Plain, name: "plan.pdf".into(), size: 48_300 };
    let mut telegram = Telegram::with_content(content);
    assert_eq!(telegram.lines()[1], "18:02  Anna  [File plan.pdf, 47k]");
    telegram.press("up RET");
    let save = Call::Save { chat: ANNA, message: MessageId(1) };
    assert_eq!(telegram.calls(), [save]);
    let id = telegram.last();
    telegram.progress(id, 12_300, Some(48_300));
    assert_eq!(telegram.lines()[1], "18:02  Anna  [File plan.pdf, 12k of 47k]");
    telegram.press("RET");
    assert_eq!(telegram.message(), "The file is already being saved");
    telegram.press("C-x C-c");
    assert!(telegram.session.effects.contains(&Effect::Quit), "it continues without a window");
    telegram.answer(Ok(Answer::Saved { path: "/home/anna/Downloads/plan.pdf".into() }));
    assert_eq!(telegram.message(), "Saved /home/anna/Downloads/plan.pdf");
    assert_eq!(telegram.lines()[1], "18:02  Anna  [File plan.pdf, 47k]");

    telegram.press("RET");
    let id = telegram.last();
    telegram.press("C-c C-k");
    assert_eq!(telegram.calls().last(), Some(&Call::Cancel { id }));
    telegram.answer(Err(Problem::Canceled));
    assert_eq!(telegram.message(), "");
    telegram.press("up RET");
    assert_eq!(telegram.message(), "There is no file, voice message or reply on this line");
}

#[test]
fn enter_goes_to_the_original_of_a_reply() {
    let mut telegram = Telegram::new(0);
    telegram.press("RET");
    let mut all = messages(60..=79);
    all.extend([reply_to(61, 80), reply_to(5, 81)]);
    telegram.answer(Ok(Answer::Messages { messages: all, is_start: false }));
    // The first original is loaded, so only the other one is requested, and only once.
    let find = Call::Find { chat: ANNA, messages: vec![MessageId(5)] };
    assert_eq!(telegram.calls(), [find]);
    telegram.answer(Ok(Answer::Found(vec![message(5, "Anna", "number 5")])));
    let lines = telegram.lines();
    assert_eq!(
        lines[7..11],
        [
            "18:02  Ben   \u{2502} Anna: number 61",
            "             Yes",
            "18:02        \u{2502} Anna: number 5",
            "             Yes",
        ]
    );
    assert_eq!(telegram.calls(), []);

    // The cursor goes to a message that is not visible.
    telegram.press("up up up RET");
    let cursor_line = |telegram: &mut Telegram| {
        let rows = telegram.draw();
        let row = rows.iter().find(|row| !row.cursors.is_empty()).unwrap();
        (line(row), row.cursors[0])
    };
    assert_eq!(cursor_line(&mut telegram), ("18:02        number 61".into(), 13));

    // Earlier messages are loaded until the original is there.
    telegram.press("M-> up RET");
    let read = |before| Call::Read { chat: ANNA, before: Some(MessageId(before)) };
    assert_eq!(telegram.calls(), [read(60)]);
    assert_eq!(telegram.message(), "Loading earlier messages");
    telegram.answer(Ok(Answer::Messages { messages: messages(30..=59), is_start: false }));
    assert_eq!(telegram.calls(), [read(30)]);
    telegram.answer(Ok(Answer::Messages { messages: messages(1..=29), is_start: true }));
    assert_eq!(cursor_line(&mut telegram).0, "18:02        number 5");
}

#[test]
fn a_reply_to_a_deleted_message_has_no_original_to_go_to() {
    let mut telegram = Telegram::new(0);
    telegram.press("RET");
    let messages = vec![message(4, "Anna", "four"), reply_to(2, 5)];
    telegram.answer(Ok(Answer::Messages { messages, is_start: false }));
    let find = Call::Find { chat: ANNA, messages: vec![MessageId(2)] };
    assert!(telegram.calls().contains(&find), "{:?}", telegram.calls());
    let find = telegram.requests.iter().find(|request| request.call == find).unwrap().id;
    telegram.requests.clear();
    telegram.reply(find, Ok(Answer::Found(Vec::new())));
    assert_eq!(telegram.lines()[2], "18:02  Ben   \u{2502} Deleted message");
    telegram.press("up RET");
    assert_eq!(telegram.message(), "The original message was deleted");
}

#[test]
fn new_reactions_do_not_load_a_picture_again() {
    let mut telegram = Telegram::with_content(Content::Picture { size: [84, 60] });
    telegram.answer(Ok(Answer::Picture { size: [1, 1], pixels: vec![0; 4] }));
    let count = telegram.lines().len();
    let reactions = vec![Reaction { emoji: "\u{1f44d}".into(), count: 3, is_own: false }];
    telegram.tell(Event::Reactions { chat: ANNA, message: MessageId(1), reactions });
    assert_eq!(telegram.lines().len(), count + 1);
    assert_eq!(telegram.lines()[count - 1].trim_start(), "\u{1f44d} 3");
    assert_eq!(telegram.calls(), [Call::Watch { chat: ANNA, messages: vec![MessageId(1)] }]);
}

#[test]
fn enter_plays_and_stops_the_voice_message_at_the_cursor() {
    let mut telegram = Telegram::with_content(Content::Voice { seconds: 67 });
    telegram.press("up RET");
    assert_eq!(telegram.calls(), [Call::Play { chat: ANNA, message: MessageId(1) }]);
    let id = telegram.last();
    telegram.progress(id, 12_900, None);
    assert_eq!(telegram.lines()[1], "18:02  Anna  [Voice 0:12 of 1:07]");
    telegram.press("RET");
    assert_eq!(telegram.calls().last(), Some(&Call::Cancel { id }));
    telegram.answer(Err(Problem::Canceled));
    assert_eq!(telegram.lines()[1], "18:02  Anna  [Voice 1:07]");
    telegram.press("RET");
    telegram.answer(Err(Problem::System("There is no device for sound".into())));
    assert_eq!(telegram.message(), "There is no device for sound");
}

#[test]
fn a_file_goes_out_with_the_text_as_its_caption() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("h i C-c C-a");
    let bottom = telegram.bottom();
    assert_eq!(bottom, "Attach file: ~/");
    telegram.press("p l a n RET");
    assert_eq!(telegram.file.as_ref().unwrap().1, "~/plan");
    telegram.select("plan", 48_300);
    assert_eq!(telegram.lines()[2..], ["Attachment: [File plan, 47k]", "> hi"]);
    telegram.press("RET");
    let calls = telegram.calls();
    let [Call::SendFile { chat: ANNA, file, form: Form::File, text, original: None }] = &calls[..]
    else {
        panic!("{calls:?}")
    };
    assert_eq!((file.id(), text.as_str()), (FileId(7), "hi"));
    let id = telegram.last();
    telegram.progress(id, 12_300, Some(48_300));
    let lines = ["...    You   [File plan, 12k of 47k]", "             hi", "> "];
    assert_eq!(telegram.lines()[2..], lines);
    // Another message does not wait for the file.
    telegram.press("o k RET");
    assert_eq!(
        telegram.calls().last(),
        Some(&Call::Send { chat: ANNA, text: "ok".into(), original: None })
    );

    telegram.reply(id, Err(Problem::Refused("The file is too large".into())));
    assert_eq!(telegram.message(), "The file is too large");
    let lines = ["...    You   ok", "Attachment: [File plan, 47k]", "> hi"];
    assert_eq!(telegram.lines()[2..], lines);
    telegram.press("C-c C-k");
    assert_eq!(telegram.lines()[2..], ["...    You   ok", "> hi"]);
    telegram.press("C-c C-k");
    assert_eq!(telegram.message(), "There is no reply, attachment, recording or transfer");
}

#[test]
fn the_name_of_a_file_decides_whether_it_is_a_picture() {
    for (keys, name, label) in [
        ("C-c C-a", "sea.JPG", "[Picture sea.JPG, 47k]"),
        ("C-c C-f", "sea.JPG", "[File sea.JPG, 47k]"),
        ("C-c C-a", "sea.gif", "[File sea.gif, 47k]"),
        ("C-c C-a", "png", "[File png, 47k]"),
    ] {
        let mut telegram = Telegram::with(0, 1..=1);
        telegram.attach(keys, name);
        assert_eq!(telegram.lines()[2], format!("Attachment: {label}"));
    }
}

#[test]
fn a_file_that_is_not_sent_is_not_lost_without_a_question() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.attach("C-c C-a", "plan.pdf");
    telegram.press("C-x k");
    let bottom = telegram.bottom();
    assert_eq!(bottom, "Anna has unfinished work. Discard it (d) or cancel (n)? ");
    // The cursor stays in the empty input when the attachment appears above it.
    telegram.press("n RET C-c C-k");
    let calls = telegram.calls();
    assert!(matches!(calls[..], [Call::SendFile { .. }, Call::Cancel { .. }]), "{calls:?}");
    telegram.answer(Err(Problem::Canceled));
    assert_eq!(telegram.lines()[2..], ["Attachment: [File plan.pdf, 47k]", "> "]);
    telegram.end("The keyring is locked");
    assert_eq!(telegram.lines()[2..], ["Attachment: [File plan.pdf, 47k]", "> "]);
}

#[test]
fn a_recording_is_sent_or_discarded() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("h i C-c C-v");
    assert_eq!(telegram.calls(), [Call::Record]);
    let recording = telegram.last();
    assert_eq!(telegram.lines()[2..], ["Recording: 0:00", "> hi"]);
    telegram.progress(recording, 5_400, None);
    assert_eq!(telegram.lines()[2], "Recording: 0:05");
    telegram.press("C-c C-v");
    assert_eq!(telegram.message(), "The recording in Anna is not sent yet");
    telegram.press("RET");
    assert_eq!(
        telegram.calls().last(),
        Some(&Call::SendVoice { chat: ANNA, recording, original: None })
    );
    assert_eq!(telegram.lines()[2..], ["...    You   [Voice 0:05]", "> hi"]);
    let id = telegram.last();
    telegram.reply(recording, Ok(Answer::Done));
    telegram.press("C-c C-v");
    assert_eq!(telegram.message(), "The last voice message is not sent yet");
    telegram.reply(id, Err(Problem::Offline));
    assert_eq!(telegram.lines()[2..], ["Recording: 0:05", "> hi"], "it can be sent again");
    telegram.press("RET");
    telegram.answer(Ok(Answer::Sent(None)));
    assert_eq!(telegram.lines()[2..], ["> hi"]);

    telegram.press("C-c C-v");
    let recording = telegram.last();
    telegram.press("C-c C-k");
    assert_eq!(telegram.calls().last(), Some(&Call::Cancel { id: recording }));
    assert_eq!(telegram.lines()[2..], ["> hi"]);
    telegram.answer(Err(Problem::Canceled));
    assert_eq!(telegram.message(), "");
}

#[test]
fn a_recording_ends_with_its_chat() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("C-c C-v");
    let recording = telegram.last();
    telegram.press("C-x k d");
    assert_eq!(telegram.name(), "*telegram*");
    assert_eq!(telegram.calls().last(), Some(&Call::Cancel { id: recording }));

    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("C-c C-v");
    telegram.answer(Err(Problem::System("There is no device for sound".into())));
    assert_eq!(telegram.message(), "There is no device for sound");
    assert_eq!(telegram.lines()[2..], ["> "]);
}

#[test]
fn a_sign_out_keeps_an_unsent_message() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("h i");
    telegram.tell(Event::State(State::SignedOut));
    assert_eq!(telegram.name(), "Anna");
    assert_eq!(telegram.lines(), ["Loading messages", "> hi"]);
    assert_eq!(telegram.message(), "You are signed out of Telegram");
    telegram.tell(Event::State(State::Connecting));
    telegram.requests.clear();
    telegram.tell(Event::State(State::Online));
    assert_eq!(telegram.calls(), [Call::Read { chat: ANNA, before: None }]);

    // A message without a reply returns to the input.
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("h i RET");
    telegram.tell(Event::State(State::SignedOut));
    assert_eq!(telegram.lines(), ["Loading messages", "> hi"]);
    assert!(telegram.message().starts_with("Telegram did not respond"));

    let mut telegram = Telegram::with(0, 1..=1);
    telegram.tell(Event::State(State::SignedOut));
    assert_eq!(telegram.name(), "*telegram*", "a chat without an unsent message is closed");
}

#[test]
fn a_message_is_not_lost_without_a_question_while_it_is_sent() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("h i RET C-x k");
    let bottom = |telegram: &mut Telegram| telegram.session.editor.screen(12, 54).bottom;
    let question = "Anna has unfinished work. Discard it (d) or cancel (n)? ";
    assert_eq!(bottom(&mut telegram), question);
    telegram.press("n C-x C-c");
    assert_eq!(bottom(&mut telegram), "Anna has unfinished work. Quit anyway? (y/n) ");
    telegram.press("n C-x k d C-x C-c");
    assert_eq!(bottom(&mut telegram), "A Telegram message is not sent yet. Quit anyway? (y/n) ");
}

#[test]
fn missing_messages_are_requested_until_they_arrive() {
    let mut telegram = Telegram::with(0, 1..=3);
    telegram.tell(Event::Outdated { chat: ANNA });
    let read = Call::Read { chat: ANNA, before: None };
    assert_eq!(telegram.calls(), slice::from_ref(&read));
    telegram.answer(Err(Problem::Offline));
    telegram.tell(Event::Chats(chats(1)));
    telegram.tell(Event::State(State::Online));
    assert_eq!(telegram.calls(), slice::from_ref(&read));
    // The messages before this one are missing, so it does not count as read.
    let news = message(9, "Anna", "number 9");
    telegram.tell(Event::Message { chat: ANNA, message: news });
    telegram.lines();
    assert_eq!(telegram.calls(), [read]);
    telegram.answer(Ok(Answer::Messages { messages: messages(1..=9), is_start: true }));
    telegram.lines();
    assert_eq!(telegram.calls(), [Call::Seen { chat: ANNA, message: MessageId(9) }]);
}

#[test]
fn a_chat_that_did_not_load_loads_when_it_is_opened_again() {
    let mut telegram = Telegram::new(0);
    telegram.press("RET");
    telegram.answer(Err(Problem::Refused("Telegram requires a pause of 9 seconds".into())));
    assert_eq!(telegram.lines(), ["Loading messages", "> "]);
    telegram.press("M-x t e l e g r a m RET RET");
    assert_eq!(telegram.calls(), [Call::Read { chat: ANNA, before: None }]);
    telegram.press("M-x t e l e g r a m RET RET");
    assert_eq!(telegram.calls().len(), 1, "the request is still running");
}

#[test]
fn an_undo_of_the_input_survives_new_messages() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("o n e SPC t w o C-a C-k");
    assert_eq!(telegram.lines()[2..], ["> "]);
    let news = message(2, "Anna", "number 2");
    telegram.tell(Event::Message { chat: ANNA, message: news });
    telegram.press("C-/");
    assert_eq!(telegram.lines()[2..], ["18:02        number 2", "> one two"]);
}

#[test]
fn a_recording_stops_with_its_chat_while_another_chat_sends_a_file() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.attach("C-c C-a", "plan.pdf");
    telegram.press("RET M-x t e l e g r a m RET n RET");
    telegram.answer(Ok(Answer::Messages { messages: messages(1..=1), is_start: true }));
    telegram.press("C-c C-v");
    let recording = telegram.last();
    telegram.press("C-x k d");
    assert_eq!(telegram.calls().last(), Some(&Call::Cancel { id: recording }));
}

#[test]
fn the_next_recording_does_not_wait_for_a_closed_chat() {
    for result in [Ok(Answer::Sent(None)), Err(Problem::Offline)] {
        let mut telegram = Telegram::with(0, 1..=1);
        telegram.press("C-c C-v");
        let recording = telegram.last();
        telegram.press("RET C-x k d");
        let is_lost = result.is_err();
        telegram.answer(result);
        let cancel = Call::Cancel { id: recording };
        assert_eq!(telegram.calls().contains(&cancel), is_lost);
        telegram.press("RET");
        telegram.answer(Ok(Answer::Messages { messages: messages(1..=1), is_start: true }));
        telegram.press("C-c C-v");
        assert_eq!(telegram.calls().last(), Some(&Call::Record));
    }
}

#[test]
fn a_recording_stays_when_the_microphone_fails() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("C-c C-v");
    let recording = telegram.last();
    telegram.progress(recording, 5_400, None);
    telegram.answer(Ok(Answer::Stopped { reason: "The microphone is gone".into() }));
    let text = "The microphone is gone. The recording until then is not lost";
    assert_eq!(telegram.message(), text);
    assert_eq!(telegram.lines()[2..], ["Recording: 0:05", "> "]);
    telegram.press("RET");
    assert_eq!(
        telegram.calls().last(),
        Some(&Call::SendVoice { chat: ANNA, recording, original: None })
    );
}

#[test]
fn a_line_break_in_a_name_does_not_move_the_input() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.attach("C-c C-a", "plan\nof\u{2029}a\u{202e}.pdf");
    assert_eq!(telegram.lines()[2..], ["Attachment: [File plan of a.pdf, 47k]", "> "]);
    let content = Content::File { kind: FileKind::Plain, name: "a\nb".into(), size: 9 };
    let news = Message { content, ..message(2, "Ben\nBig", "") };
    telegram.tell(Event::Message { chat: ANNA, message: news });
    assert_eq!(telegram.lines()[2], "18:02  Ben Big  [File a b, 9]");
    telegram.press("h i RET");
    let sent = telegram.calls().pop();
    assert!(matches!(sent, Some(Call::SendFile { text, .. }) if text == "hi"));

    let mut list = chats(0);
    list[0].name = "Anna\nTeam".into();
    telegram.tell(Event::Chats(list));
    telegram.press("M-x t e l e g r a m RET n RET");
    assert_eq!(telegram.calls().last(), Some(&Call::Read { chat: TEAM, before: None }));
}

#[test]
fn a_draft_with_a_file_remains_open_after_a_sign_out() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.attach("C-c C-a", "plan.pdf");
    telegram.tell(Event::State(State::SignedOut));
    assert_eq!(telegram.lines(), ["Loading messages", "Attachment: [File plan.pdf, 47k]", "> "]);
    let text = "You are signed out of Telegram. Unsent messages remain open";
    assert_eq!(telegram.message(), text);
    let close = interface::Call::Finish { file: FileId(7), is_complete: false };
    assert!(!telegram.host.contains(&close));
    telegram.press("C-c C-k");
    assert!(telegram.host.contains(&close), "the host does not need the file any more");
}

#[test]
fn an_empty_file_is_not_attached() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("C-c C-a a RET");
    telegram.select("empty.txt", 0);
    assert_eq!(telegram.message(), "The file is empty");
    assert_eq!(telegram.lines()[2..], ["> "]);
}

#[test]
fn a_command_ends_the_connection() {
    let mut telegram = Telegram::with(0, 1..=1);
    let disconnect = "M-x t e l e g r a m - d i s c o n n e c t RET";
    telegram.press("h i RET");
    telegram.press(disconnect);
    assert_eq!(telegram.message(), "A Telegram message is not sent yet");
    assert!(!telegram.chats.is_over());
    telegram.answer(Ok(Answer::Sent(None)));
    telegram.press(disconnect);
    assert!(telegram.chats.is_over());

    let mut telegram = Telegram::installed();
    telegram.press(disconnect);
    let text = "There is no connection to Telegram. M-x telegram connects";
    assert_eq!(telegram.message(), text);
}

#[test]
fn the_chats_are_loaded_again_after_a_failure() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.end("The keyring is locked");
    telegram.press("M-x t e l e g r a m RET");
    telegram.requests.clear();
    telegram.tell(Event::State(State::Online));
    assert_eq!(telegram.calls(), [Call::Read { chat: ANNA, before: None }]);
}

impl Telegram {
    /// Closes the window, and opens another one.
    fn change_window(&mut self) {
        let next = Self::installed();
        self.session = next.session;
        self.chats.hear(ToPlugin::Detached);
    }

    /// Connects the new window to the plugin, as the host does.
    fn attach_window(&mut self) {
        while self.messages.try_recv().is_ok() {}
        let effects =
            self.session.editor.hear(HostEvent::PluginWaits { plugin: "telegram".into() });
        self.session.take(effects);
        self.settle();
    }
}

#[test]
fn a_new_window_has_the_count_and_the_list_of_the_running_client() {
    let mut telegram = Telegram::with(3, 1..=3);
    telegram.change_window();
    assert!(!telegram.chats.is_over(), "the connection stays");
    telegram.attach_window();
    assert_eq!(telegram.name(), "a.rs", "the file stays on the screen");
    assert!(telegram.mode().ends_with("Telegram:1"), "{}", telegram.mode());
    telegram.requests.clear();
    telegram.press("M-x t e l e g r a m RET");
    assert_eq!(telegram.lines().len(), 2);
    assert_eq!(telegram.calls(), [], "the client is already running");
    telegram.press("RET");
    assert_eq!(telegram.calls(), [Call::Read { chat: ANNA, before: None }]);
}

#[test]
fn without_a_session_the_plugin_ends_with_its_window() {
    let mut telegram = signing_in();
    let id = telegram.last();
    telegram.change_window();
    telegram.forward();
    assert_eq!(telegram.calls().last(), Some(&Call::Cancel { id }));
    assert!(telegram.chats.is_over());
}

#[test]
fn a_message_that_fails_without_a_window_is_in_the_next_one() {
    let mut telegram = Telegram::with(0, 1..=1);
    telegram.press("h i");
    telegram.attach("C-c C-a", "plan.pdf");
    telegram.press("RET");
    telegram.change_window();
    telegram.answer(Err(Problem::Refused("You cannot write in this chat".into())));
    telegram.chats.receive(FromTelegram::Event(Event::State(State::SignedOut)));
    assert!(!telegram.chats.is_over(), "the message is not lost");
    telegram.attach_window();
    telegram.press("C-x b A n n a RET");
    assert_eq!(telegram.name(), "Anna");
    assert_eq!(telegram.lines()[1..], ["Attachment: [File plan.pdf, 47k]", "> hi"]);
}

#[test]
fn sound_stops_with_the_window_and_messages_go_on() {
    let mut telegram = Telegram::with_content(Content::Voice { seconds: 67 });
    telegram.press("h i RET up up RET");
    let [Call::Send { .. }, Call::Play { .. }] = telegram.calls()[..] else { panic!() };
    let play = telegram.last();
    telegram.press("C-c C-v");
    let recording = telegram.last();
    telegram.requests.clear();
    telegram.change_window();
    telegram.forward();
    let cancel = [Call::Cancel { id: play }, Call::Cancel { id: recording }];
    assert_eq!(telegram.calls(), cancel);
}

/// An event while a chat is open.
#[derive(Clone, Debug)]
enum Step {
    Key(&'static str),
    Hear(i32, String),
    Delete(i32),
    React(i32, usize),
    Outdated,
    Answer,
    Unread(u32),
    Size(usize, usize),
    Focus(bool),
    Paste(String),
    Progress(u64),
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
        "C-c C-v",
        "C-c C-k",
        "C-c C-r",
        "C-c ! RET",
        "C-c C-e",
        "C-c C-d",
        "y",
        "C-c C-a a RET",
    ];
    prop_oneof![
        6 => prop::sample::select(keys.to_vec()).prop_map(Step::Key),
        2 => (1..60, "[a-z\u{6f22}\u{e9} \n]{0,90}").prop_map(|(id, text)| Step::Hear(id, text)),
        1 => (1..60).prop_map(Step::Delete),
        1 => (1..60, 0_usize..40).prop_map(|(id, count)| Step::React(id, count)),
        1 => Just(Step::Outdated),
        3 => Just(Step::Answer),
        1 => (0_u32..40).prop_map(Step::Unread),
        1 => (1_usize..30, 7_usize..90).prop_map(|(rows, width)| Step::Size(rows, width)),
        1 => any::<bool>().prop_map(Step::Focus),
        1 => "[a-z\u{6f22}\t \n]{0,90}".prop_map(Step::Paste),
        1 => (0_u64..100_000).prop_map(Step::Progress),
    ]
}

/// Returns the reply to a request.
fn reply(request: &Request) -> Option<FromTelegram> {
    let answer = match &request.call {
        Call::Read { before, .. } => {
            let end = before.map_or(40, |before| before.0 - 1);
            let start = (end - 15).max(1);
            Answer::Messages { messages: messages(start..=end), is_start: start == 1 }
        }
        Call::Send { text, .. } | Call::SendFile { text, .. } => {
            Answer::Sent(Some(message(70, "", text)))
        }
        Call::Find { messages, .. } => {
            let found = messages.iter().filter(|message| message.0 % 2 == 0);
            Answer::Found(found.map(|found| message(found.0, "Anna", "found")).collect())
        }
        Call::Picture { .. } => Answer::Picture { size: [1, 1], pixels: vec![0; 4] },
        Call::SendVoice { .. } => Answer::Sent(None),
        _ => return None,
    };
    Some(FromTelegram::Reply(Reply { id: request.id, result: Ok(answer) }))
}

/// Creates a message with a random text. Its number decides about its sender and its content.
fn random(id: i32, text: &str) -> Message {
    let sender = if id % 5 == 0 { "" } else { "Ben" };
    let content = match id % 7 {
        0 => Content::Picture { size: [400, 300] },
        1 => Content::Voice { seconds: 9 },
        _ => Content::Text,
    };
    let original = (id % 3 == 0)
        .then(|| Original { id: MessageId((id * 7) % 60), quote: text.chars().take(9).collect() });
    Message { content, original, is_edited: id % 4 == 0, ..message(id, sender, text) }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn a_chat_stays_whole_whatever_happens(steps in prop::collection::vec(step(), 1..60)) {
        let mut telegram = Telegram::with(3, 25..=40);
        for step in steps {
            let is_key = matches!(step, Step::Key(keys) if keys != "C-x b RET");
            match step {
                Step::Key(keys) => telegram.press(keys),
                Step::Hear(id, text) => {
                    telegram.tell(Event::Message { chat: ANNA, message: random(id, &text) });
                }
                Step::Delete(id) => {
                    telegram.tell(Event::Deleted { chat: ANNA, messages: vec![MessageId(id)] });
                }
                Step::React(id, count) => {
                    let reaction = Reaction { emoji: "\u{1f44d}".into(), count, is_own: false };
                    let (message, reactions) = (MessageId(id), vec![reaction; count % 9]);
                    telegram.tell(Event::Reactions { chat: ANNA, message, reactions });
                }
                Step::Outdated => telegram.tell(Event::Outdated { chat: ANNA }),
                Step::Unread(count) => telegram.tell(Event::Chats(chats(count))),
                Step::Answer => {
                    let answers: Vec<_> = telegram.requests.iter().filter_map(reply).collect();
                    telegram.requests.clear();
                    for answer in answers {
                        telegram.hear(answer);
                    }
                    if telegram.file.is_some() {
                        telegram.select("a.png", 9);
                    }
                }
                Step::Size(rows, width) => telegram.resize(rows, width),
                Step::Paste(text) => telegram.paste(&text),
                Step::Progress(done) => {
                    if let Some(id) = telegram.requests.last().map(|request| request.id) {
                        telegram.progress(id, done, Some(100_000));
                    }
                }
                Step::Focus(has_focus) => telegram.focus(has_focus),
            }
            let rows = telegram.draw();
            let (most, width) = telegram.size;
            prop_assert!(rows.len() <= most);
            if telegram.name() != "Anna" {
                continue;
            }
            for row in &rows {
                let last = row.cursors.iter().max();
                prop_assert!(last.is_none_or(|cell| *cell < width), "{row:?} in {width}");
            }
            let has_cursor = rows.iter().any(|row| !row.cursors.is_empty());
            prop_assert!(has_cursor || !is_key, "the cursor is not visible after a key");
            // The input is after all messages, and no key can change the text before it.
            let text = telegram.session.text();
            let head = telegram.session.editor.document().selections().primary().head;
            prop_assert!(head <= text.chars().count());
            prop_assert!(text.contains('\n'), "the messages are gone: {text:?}");
        }
    }
}
