//! An open chat with the next message of the user.

use std::collections::BTreeMap;

use text_editor_interface::chat::{Talk, items_before, line, talk_skeleton};
use text_editor_interface::clock::Clock;
use text_editor_interface::{Line, Mirror, Tone, ViewId};

use crate::chat::{Chat, ChatId, ChatKind};
use crate::client::NetworkView;
use crate::history::{Kind, MessageId};
use crate::interface::{SendId, State};
use crate::text::{plain, without_password};

/// The items of the messages that are being sent. The item of another message is its position, which
/// is smaller.
const SENDING: u64 = 1 << 63;

/// A chat in the window.
#[derive(Debug)]
pub(super) struct Room {
    pub chat: ChatId,
    pub view: ViewId,
    pub name: String,
    pub mirror: Mirror,
    /// Whether the lines have all messages.
    pub is_current: bool,
    /// Whether something else than the lines has changed, such as the topic.
    pub is_changed: bool,
    /// The text of messages that were not sent while no window was open.
    pub returned: String,
    /// The first message that was new when the user came to the chat.
    pub first_new: Option<MessageId>,
    /// Whether the view has to show the first new message.
    pub goes_to_new: bool,
    /// The messages on their way with their texts. A command is here without its text.
    sending: BTreeMap<SendId, Option<String>>,
    lines: Vec<Line>,
    /// The line before the first new message.
    border: Option<usize>,
}

impl Room {
    pub(super) fn new(chat: ChatId, view: ViewId, name: String) -> Self {
        Self {
            chat,
            view,
            name,
            mirror: Mirror::default(),
            is_current: false,
            is_changed: false,
            returned: String::new(),
            first_new: None,
            goes_to_new: false,
            sending: BTreeMap::new(),
            lines: Vec::new(),
            border: None,
        }
    }

    /// Whether the chat has something that would be lost if the user closed it.
    pub(super) fn is_unfinished(&self) -> bool {
        !self.sending.is_empty() || !self.returned.is_empty()
    }

    /// Returns the number of messages on their way.
    pub(super) fn sending(&self) -> usize {
        self.sending.len()
    }

    pub(super) fn send(&mut self, id: SendId, text: Option<String>) {
        self.sending.insert(id, text);
        self.is_current = false;
    }

    /// Removes a message that was on its way. Returns whether this chat had it.
    pub(super) fn end_sending(&mut self, id: SendId) -> bool {
        let is_known = self.sending.remove(&id).is_some();
        self.is_current &= !is_known;
        is_known
    }

    pub(super) fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// Returns the line before the first new message, once after the user has opened the chat.
    pub(super) fn take_border(&mut self) -> Option<usize> {
        self.border.filter(|_| std::mem::take(&mut self.goes_to_new))
    }

    /// Returns the last message that ends before a line.
    pub(super) fn last_before(&self, end: usize) -> Option<MessageId> {
        let mut items = items_before(&self.lines, end);
        items.find(|item| item & SENDING == 0).map(|item| MessageId(item.cast_signed()))
    }

    /// Arranges all messages in lines.
    pub(super) fn arrange(&mut self, chat: &Chat, nick: &str, clock: &Clock, width: usize) {
        let messages = || chat.history.messages();
        let texts = self.sending.iter().filter_map(|(id, text)| Some((id, text.as_ref()?)));
        let names: Vec<_> = messages().map(|message| name(&message.sender, message.kind)).collect();
        let own = texts.clone().next().map(|_| nick);
        let mut talk = Talk::new(names.iter().map(String::as_str).chain(own), width);
        self.border = None;
        for (message, name) in messages().zip(&names) {
            let time = clock.time(message.time.div_euclid(1000));
            talk.day(&time.day);
            if self.first_new == Some(message.id) {
                self.border = Some(talk.mark_new());
            }
            let tone = if message.is_mention { Tone::New } else { Tone::Quiet };
            let content = match message.kind {
                Kind::Text | Kind::Notice => talk.text(&message.text, Tone::Plain),
                Kind::Action => talk.text(&format!("* {}", message.text), Tone::Plain),
                Kind::Event => talk.text(&message.text, tone),
            };
            let sender = (!name.is_empty()).then_some((name.as_str(), tone));
            talk.add(message.id.0.cast_unsigned(), &time.clock, sender, content);
        }
        for (SendId(id), text) in texts {
            let content = text.lines().flat_map(|line| talk.text(line, Tone::Quiet)).collect();
            talk.add(SENDING | id, "...", Some((nick, Tone::Quiet)), content);
        }
        self.lines = talk.into_lines();
        if self.lines.is_empty() {
            if chat.is_loading() {
                self.lines = talk_skeleton(width);
            } else {
                self.lines.push(line(0, "No messages yet", Tone::Quiet));
            }
        }
        self.is_current = true;
        self.is_changed = false;
    }
}

/// Returns the name of a sender for the view. A program has marks, as in most clients.
fn name(sender: &str, kind: Kind) -> String {
    match kind {
        Kind::Event => String::new(),
        Kind::Notice if !sender.is_empty() => format!("-{sender}-"),
        _ => sender.into(),
    }
}

/// Returns the text that a chat shows until the server has a message, or `None` for a command.
pub(super) fn shown(chat: &str, input: &str) -> Option<String> {
    let text = match input.strip_prefix('/') {
        Some(rest) if rest.starts_with('/') => rest,
        Some(rest) => return rest.strip_prefix("me ").map(|text| format!("* {}", plain(text))),
        None => input,
    };
    let hidden = without_password(chat, text);
    Some(hidden.unwrap_or_else(|| text.lines().map(plain).collect::<Vec<_>>().join("\n")))
}

/// Returns the state of a chat for the mode line.
pub(super) fn status(chat: &Chat, network: NetworkView<'_>) -> String {
    let name = network.name();
    match (network.state(), chat.kind) {
        (State::Connecting, _) => format!("{name}, connecting"),
        (State::Online, ChatKind::Channel) if !chat.is_joined => format!("{name}, not joined"),
        (State::Online, ChatKind::Channel) => {
            let count = chat.members().count();
            let people = if count == 1 { "person" } else { "people" };
            let gap = if chat.topic.is_empty() { "" } else { ": " };
            format!("{name}, {count} {people}{gap}{}", chat.topic)
        }
        (State::Online, ChatKind::Person) if chat.is_away => format!("{name}, away"),
        (State::Online, _) => name.into(),
        _ => format!("{name}, offline"),
    }
}
