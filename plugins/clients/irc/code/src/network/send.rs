//! The messages of the user, from the input to the confirmation of the server.

use super::{Network, Phase, SECOND};
use crate::chat::ChatKind;
use crate::history::{Kind, Message, MessageId};
use crate::line::Line;
use crate::text::{plain, split, without_password};
use crate::{Change, Problem, SendId};

/// The time in which a server that repeats the messages of the user has to do so.
const ECHO: i64 = 60 * SECOND;
/// The longest user name and host with their marks, if the server has not sent the real ones.
const LONGEST_ORIGIN: usize = 1 + 11 + 1 + 64;

/// A line of a message. A long message has several ones.
#[derive(Clone, Debug)]
pub(super) struct Part {
    id: u64,
    send: SendId,
    chat: u32,
    target: String,
    text: String,
    kind: Kind,
    /// The part of the input that is not sent before this part, for the case that it fails.
    rest: String,
    written_at: Option<i64>,
}

impl Part {
    fn line(&self, has_labels: bool) -> Line {
        let command = if self.kind == Kind::Notice { "NOTICE" } else { "PRIVMSG" };
        let text = match self.kind {
            Kind::Action => format!("\u{1}ACTION {}\u{1}", self.text),
            _ => self.text.clone(),
        };
        let line = Line::new(command, [self.target.as_str(), text.as_str()]);
        if has_labels { line.with_tag("label", &self.id.to_string()) } else { line }
    }
}

impl Network {
    /// Sends a message to a person or a channel. `command` is the start of the input before the text,
    /// such as `/me `. The reply is a [`Change::Sent`] or a
    /// [`Change::NotSent`] with this number.
    pub(super) fn send_text(
        &mut self,
        chat: u32,
        target: &str,
        text: &str,
        kind: Kind,
        command: &str,
        id: SendId,
    ) -> Result<(), Problem> {
        if self.phase != Phase::Online {
            return Err(Problem::Offline);
        }
        let limit = self.longest_text(target, kind);
        let has_labels = self.has("labeled-response") && self.has("echo-message");
        let mut has_part = false;
        for piece in text.lines().flat_map(|line| split(line, limit)) {
            if piece.trim().is_empty() {
                continue;
            }
            // Each piece is a slice of the text.
            let rest = &text[piece.as_ptr().addr() - text.as_ptr().addr()..];
            // Two slashes at the start of an input send one.
            let command = if command.is_empty() && rest.starts_with('/') { "/" } else { command };
            let part = Part {
                id: self.next_part,
                send: id,
                chat,
                target: target.into(),
                text: piece.into(),
                kind,
                rest: format!("{command}{rest}"),
                written_at: None,
            };
            self.next_part += 1;
            self.outbox.own(part.line(has_labels), Some(part.id));
            self.parts.push_back(part);
            has_part = true;
        }
        if has_part { Ok(()) } else { Err(Problem::Empty) }
    }

    /// Returns the number of bytes for the message in one line. The server adds the name of the user to
    /// the line before it sends it to the others.
    fn longest_text(&self, target: &str, kind: Kind) -> usize {
        let source = self.source_length.unwrap_or(self.nick.len() + LONGEST_ORIGIN);
        let command = if kind == Kind::Notice { "NOTICE" } else { "PRIVMSG" };
        let around = ":".len()
            + source
            + " ".len()
            + command.len()
            + " ".len()
            + target.len()
            + " :\r\n".len()
            + if kind == Kind::Action { "\u{1}ACTION \u{1}".len() } else { 0 };
        self.server.line_length.saturating_sub(around).max(50)
    }

    pub(super) fn part_is_written(&mut self, id: u64, now: i64) {
        let has_echo = self.has("echo-message");
        let Some(place) = self.parts.iter().position(|part| part.id == id) else { return };
        if has_echo {
            self.parts[place].written_at = Some(now);
            return;
        }
        // The server does not confirm the message, so this is the last information about it.
        if let Some(part) = self.parts.remove(place) {
            let hidden = without_password(&part.target, &part.text);
            let message = Message {
                time: now,
                sender: self.nick.clone(),
                kind: part.kind,
                text: plain(&hidden.unwrap_or_else(|| part.text.clone())),
                is_own: true,
                ..Message::default()
            };
            self.add_own(part.chat, message);
            self.finish(&part);
        }
    }

    pub(super) fn add_own(&mut self, chat: u32, message: Message) {
        self.add(chat, message);
        // The user has read the messages before the own one.
        let last = self.chat(chat).and_then(|chat| chat.history.last()).map(|last| last.id);
        self.see(chat, last.unwrap_or(MessageId(0)));
    }

    fn finish(&mut self, part: &Part) {
        if !self.parts.iter().any(|other| other.send == part.send) {
            self.sent(part.send);
        }
    }

    /// Records that the server has sent a message of the user back. Returns the chat of the
    /// message.
    pub(super) fn confirm(&mut self, label: Option<&str>, target: &str, text: &str) -> Option<u32> {
        let label = label.and_then(|label| label.parse().ok());
        let case = self.server.case;
        let is_same = |part: &Part| part.text == text && case.is_same(&part.target, target);
        let place = self.parts.iter().position(|part| match label {
            Some(label) => part.id == label,
            None => part.written_at.is_some() && is_same(part),
        })?;
        let part = self.parts.remove(place)?;
        self.finish(&part);
        Some(part.chat)
    }

    /// Records that the server has refused a message. Returns whether it was one of the user.
    pub(super) fn refuse(&mut self, label: Option<&str>, target: &str, reason: &str) -> bool {
        let label: Option<u64> = label.and_then(|label| label.parse().ok());
        let case = self.server.case;
        let part = self.parts.iter().find(|part| match label {
            Some(label) => part.id == label,
            None => part.written_at.is_some() && case.is_same(&part.target, target),
        });
        let Some(part) = part.cloned() else { return false };
        self.fail(&part, reason, false);
        true
    }

    /// Ends a message at the part that was not sent, with the later parts.
    fn fail(&mut self, part: &Part, reason: &str, is_unsure: bool) {
        let send = part.send;
        let gone: Vec<_> =
            self.parts.iter().filter(|part| part.send == send).map(|part| part.id).collect();
        self.outbox.drop_messages(|id| gone.contains(&id));
        self.parts.retain(|part| part.send != send);
        self.changes.push(Change::NotSent {
            id: send,
            reason: reason.into(),
            rest: part.rest.clone(),
            is_unsure,
        });
    }

    /// Ends all messages after the connection was lost.
    pub(super) fn lose_parts(&mut self) {
        let is_written = |id| self.writing.contains(&Some(id));
        let unsure: Vec<_> = self
            .parts
            .iter()
            .filter(|part| part.written_at.is_some() || is_written(part.id))
            .map(|part| part.id)
            .collect();
        while let Some(part) = self.parts.front().cloned() {
            self.fail(&part, "The connection was lost", unsure.contains(&part.id));
        }
    }

    /// Ends the messages that the server does not confirm.
    pub(super) fn end_old_parts(&mut self, now: i64) {
        while let Some(part) = self.parts.front().cloned()
            && part.written_at.is_some_and(|at| now >= at + ECHO)
        {
            self.fail(&part, "The server did not confirm the message", true);
        }
    }

    pub(super) fn end_of_parts(&self) -> Option<i64> {
        self.parts.front().and_then(|part| part.written_at).map(|at| at + ECHO)
    }

    /// Whether the user can send to this chat.
    pub(super) fn is_writable(&self, chat: u32) -> Result<(), Problem> {
        let Some(chat) = self.chat(chat) else { return Err(Problem::NoChat) };
        match chat.kind {
            _ if self.phase != Phase::Online => Err(Problem::Offline),
            ChatKind::Server => Err(Problem::NotInServer),
            ChatKind::Channel if !chat.is_joined => Err(Problem::NotJoined),
            _ => Ok(()),
        }
    }
}
