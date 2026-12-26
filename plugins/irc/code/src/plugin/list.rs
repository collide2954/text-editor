//! The list of the networks with their chats.

use text_editor_interface::chat::{Entry, NAME, line, list};
use text_editor_interface::clock::Clock;
use text_editor_interface::{Line, Tone, keys};

pub(super) use text_editor_interface::chat::notice;

use crate::chat::{Chat, ChatId, ChatKind, NetworkId};
use crate::client::{Client, NetworkView};
use crate::history::{Kind, Message};
use crate::interface::State;

/// The number of cells between the name of a network and those of its chats.
const INDENT: usize = 2;
/// The keys above the list with their actions.
const KEYS: [(&str, &str); 9] = [
    ("RET", "open"),
    ("j", "join a channel"),
    ("k", "leave a channel"),
    ("a", "add a network"),
    ("e", "edit a network"),
    ("D", "remove a network"),
    ("c", "connect or disconnect"),
    ("t", "trust a certificate"),
    ("q", "close this list"),
];
/// The number of bytes of a fingerprint in one line.
const HALF: usize = 16;

/// Returns the item of a chat. The item of a network is the chat of its server.
fn item(chat: ChatId) -> u64 {
    u64::from(chat.network.0) << 32 | u64::from(chat.number)
}

pub(super) fn chat_of(item: u64) -> ChatId {
    let part = |bits: u64| u32::try_from(bits & u64::from(u32::MAX)).unwrap_or_default();
    ChatId { network: NetworkId(part(item >> 32)), number: part(item) }
}

/// Returns the state of all connections for the mode line.
pub(super) fn status(client: &Client) -> String {
    let networks = client.networks();
    let count = |is_wanted: fn(&State) -> bool| {
        networks.iter().filter(|network| is_wanted(&network.state())).count()
    };
    let online = count(|state| *state == State::Online);
    match networks.len() {
        0 => "IRC".into(),
        all if all == online => "IRC".into(),
        _ if count(|state| *state == State::Connecting) > 0 => "IRC, connecting".into(),
        _ if online == 0 => "IRC, offline".into(),
        all => format!("IRC, {online} of {all} networks online"),
    }
}

/// Returns the lines for a window with `width` cells.
pub(super) fn lines(client: &Client, clock: &Clock, width: usize) -> Vec<Line> {
    let networks = client.networks();
    if networks.is_empty() {
        return notice("There are no networks.\nThe key a adds one.", width);
    }
    let mut entries = Vec::new();
    // The entries that have the fingerprint of a certificate after them.
    let mut untrusted = Vec::new();
    for network in networks {
        let indent = if network.parent().is_some() { INDENT } else { 0 };
        for chat in network.chats() {
            if chat.kind == ChatKind::Server {
                entries.push(of_network(network, chat, indent, clock));
                if let State::Untrusted { fingerprint, .. } = network.state() {
                    untrusted.push((entries.len() - 1, fingerprint.to_string()));
                }
            } else {
                entries.push(of_chat(chat, indent + INDENT, clock));
            }
        }
    }
    let mut networks = list(&entries, width);
    for (index, fingerprint) in untrusted.into_iter().rev() {
        let (start, end) = fingerprint.split_at(HALF * 3);
        let item = networks[index].item;
        let line = |text: &str| Line { item, ..line(NAME, format!("SHA-256 {text}"), Tone::Plain) };
        let rest = Line { item, ..self::line(NAME + "SHA-256 ".len(), end, Tone::Plain) };
        networks.splice(index + 1..=index, [line(start), rest]);
    }
    let mut lines = keys::lines(&KEYS, width);
    lines.push(Line::default());
    lines.append(&mut networks);
    lines
}

fn of_network(network: NetworkView<'_>, server: &Chat, indent: usize, clock: &Clock) -> Entry {
    let (last, last_tone) = match network.state() {
        State::Stopped => ("not connected".into(), Tone::Quiet),
        State::Connecting => ("connecting".into(), Tone::Quiet),
        State::Online if network.is_away() => (format!("{}, away", network.nick()), Tone::Quiet),
        State::Online => (network.nick().to_owned(), Tone::Quiet),
        State::Unreachable(reason) if reason.is_empty() => {
            ("The bouncer is not connected to it".into(), Tone::Wrong)
        }
        State::Waiting { reason, until } => {
            let at = clock.time(until.div_euclid(1000)).clock;
            (format!("{reason}, next attempt {at}"), Tone::Wrong)
        }
        State::Unreachable(reason) | State::Failed(reason) | State::Untrusted { reason, .. } => {
            (reason, Tone::Wrong)
        }
    };
    Entry {
        item: item(server.id),
        count: server.history.unread(),
        count_tone: Tone::New,
        indent,
        name: network.name().into(),
        last,
        last_tone,
        ..Entry::default()
    }
}

fn of_chat(chat: &Chat, indent: usize, clock: &Clock) -> Entry {
    let last = chat.history.last();
    Entry {
        item: item(chat.id),
        count: chat.history.unread(),
        count_tone: if chat.has_news() { Tone::New } else { Tone::Quiet },
        indent,
        name: chat.name.clone(),
        name_tone: if chat.is_joined { Tone::Plain } else { Tone::Quiet },
        when: last.map_or_default(|last| clock.when(last.time.div_euclid(1000))),
        last: last.map_or_default(|last| summary(chat, last)),
        last_tone: Tone::Quiet,
    }
}

/// Returns a message in one line. It starts with the sender if that is not the name of the chat.
fn summary(chat: &Chat, message: &Message) -> String {
    let Message { sender, text, .. } = message;
    match message.kind {
        Kind::Action => format!("{sender} {text}"),
        _ if *sender == chat.name || sender.is_empty() => text.clone(),
        _ => format!("{sender}: {text}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_chat_has_an_item() {
        for (network, number) in [(1, 0), (7, 9), (u32::MAX, u32::MAX)] {
            let chat = ChatId { network: NetworkId(network), number };
            assert_eq!(chat_of(item(chat)), chat);
        }
    }
}
