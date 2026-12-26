//! The commands in the input, such as `/join #rust`.

use text_editor_interface::Secret;

use super::{Asked, Network, Phase};
use crate::chat::ChatKind;
use crate::history::Kind;
use crate::line::Line;
use crate::settings::is_nick;
use crate::{Change, Problem, SendId};

/// The commands with their parameters. Optional ones are in brackets.
pub const COMMANDS: [(&str, &str); 19] = [
    ("away", "[MESSAGE]"),
    ("back", ""),
    ("connect", ""),
    ("disconnect", ""),
    ("invite", "NICK [CHANNEL]"),
    ("join", "CHANNEL [KEY]"),
    ("kick", "NICK [REASON]"),
    ("me", "TEXT"),
    ("mode", "[MODES]"),
    ("msg", "NICK TEXT"),
    ("names", ""),
    ("nick", "NICK"),
    ("notice", "NICK TEXT"),
    ("part", "[REASON]"),
    ("query", "NICK"),
    ("quote", "LINE"),
    ("quit", ""),
    ("topic", "[TEXT]"),
    ("whois", "NICK"),
];

/// The effect of an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Said {
    /// A message is on the way.
    Message,
    Done,
    Connect,
    Disconnect,
}

/// Returns the first word and the rest.
fn word(text: &str) -> (&str, &str) {
    let text = text.trim_start();
    text.split_once(char::is_whitespace).map_or((text, ""), |(word, rest)| (word, rest.trim()))
}

impl Network {
    /// Sends a message, or runs a command. Of two slashes at the start, one is sent.
    pub(crate) fn say(
        &mut self,
        chat: u32,
        text: &str,
        id: SendId,
        now: i64,
    ) -> Result<Said, Problem> {
        let text = text.trim_end();
        let Some(command) = text.strip_prefix('/').filter(|rest| !rest.starts_with('/')) else {
            self.is_writable(chat)?;
            let text = if text.starts_with("//") { &text[1..] } else { text };
            return self.send_to_chat(chat, text, "", id);
        };
        let (name, rest) = word(command);
        let name = name.to_lowercase();
        let Some((_, usage)) = COMMANDS.iter().find(|(own, _)| *own == name) else {
            return Err(Problem::UnknownCommand(name));
        };
        let needs_more = !usage.is_empty() && !usage.starts_with('[') && rest.is_empty();
        if needs_more {
            return Err(Problem::Usage(format!("/{name} {usage}")));
        }
        match name.as_str() {
            "connect" => return Ok(Said::Connect),
            "disconnect" | "quit" => return Ok(Said::Disconnect),
            _ if self.phase != Phase::Online => return Err(Problem::Offline),
            _ => {}
        }
        self.origin = Some((chat, now));
        let usage = || Problem::Usage(format!("/{name} {usage}"));
        self.run(chat, &name, rest, id).map_err(|problem| match problem {
            Problem::Empty => usage(),
            other => other,
        })
    }

    fn send_to_chat(
        &mut self,
        chat: u32,
        text: &str,
        command: &str,
        id: SendId,
    ) -> Result<Said, Problem> {
        let target = self.chat(chat).map(|chat| chat.name.clone()).ok_or(Problem::NoChat)?;
        let kind = if command.is_empty() { Kind::Text } else { Kind::Action };
        self.send_text(chat, &target, text, kind, command, id).map(|()| Said::Message)
    }

    fn run(&mut self, chat: u32, name: &str, rest: &str, id: SendId) -> Result<Said, Problem> {
        let (first, after) = word(rest);
        match name {
            "me" => {
                self.is_writable(chat)?;
                return self.send_to_chat(chat, rest, "/me ", id);
            }
            "msg" | "notice" => {
                let is_channel = self.server.channel_of(first).is_some();
                if !is_channel && !is_nick(first) && !first.starts_with('*') {
                    return Err(Problem::Empty);
                }
                let place = match self.server.channel_of(first).map(String::from) {
                    Some(channel) => self.find(&channel).unwrap_or(0),
                    None if name == "notice" => self.find(first).unwrap_or(0),
                    None => self.talk(first),
                };
                let kind = if name == "notice" { Kind::Notice } else { Kind::Text };
                let command = format!("/{name} {first} ");
                let sent = self.send_text(place, first, after, kind, &command, id);
                return sent.map(|()| Said::Message);
            }
            "query" => {
                let number = self.talk(first);
                let opened = self.chat(number).map(|chat| Change::Opened(chat.id));
                self.changes.extend(opened);
            }
            "join" => self.ask_to_join(first, after),
            "part" => {
                let channel = self.channel(chat)?;
                self.command("PART", [channel.as_str(), rest]);
            }
            "topic" => {
                let channel = self.channel(chat)?;
                self.asked = rest.is_empty().then_some(Asked::Topic);
                self.command("TOPIC", [channel.as_str(), rest]);
            }
            "names" => {
                let channel = self.channel(chat)?;
                self.asked = Some(Asked::Names);
                self.command("NAMES", [channel.as_str()]);
            }
            "kick" => {
                let channel = self.channel(chat)?;
                self.command("KICK", [channel.as_str(), first, after]);
            }
            "mode" => {
                // Without a channel, the command is about the user.
                let target = self.channel(chat).unwrap_or_else(|_| self.nick.clone());
                let modes = rest.split_whitespace();
                self.command("MODE", std::iter::once(target.as_str()).chain(modes));
            }
            "invite" => {
                let channel = if after.is_empty() { self.channel(chat)? } else { after.into() };
                self.command("INVITE", [first, channel.as_str()]);
            }
            "nick" => {
                self.next_nick = None;
                self.command("NICK", [first]);
            }
            // With the nick twice, the server of the person answers, which knows the idle time.
            "whois" => self.command("WHOIS", [first, first]),
            "away" => {
                let message = if rest.is_empty() { "Away" } else { rest };
                self.away_message = Some(message.into());
                self.command("AWAY", [message]);
            }
            "back" => {
                self.away_message = None;
                self.command("AWAY", []);
            }
            "quote" => {
                let line = Line::read(rest).ok_or(Problem::Empty)?;
                self.outbox.own(line, None);
            }
            _ => {}
        }
        Ok(Said::Done)
    }

    /// Sends a command without the empty parameters at its end.
    fn command<'a>(&mut self, command: &str, params: impl IntoIterator<Item = &'a str>) {
        let mut params: Vec<_> = params.into_iter().collect();
        while params.last().is_some_and(|last| last.is_empty()) {
            params.pop();
        }
        self.outbox.own(Line::new(command, params), None);
    }

    fn channel(&self, chat: u32) -> Result<String, Problem> {
        match self.chat(chat) {
            Some(chat) if chat.kind == ChatKind::Channel => Ok(chat.name.clone()),
            _ => Err(Problem::NoChannel),
        }
    }

    /// Joins a channel. It is shown when the server confirms it.
    pub(crate) fn ask_to_join(&mut self, name: &str, key: &str) {
        // Many people write the name without its sign.
        let is_channel = self.server.is_channel(name);
        let name = if is_channel { name.into() } else { format!("#{name}") };
        let joined = self.find(&name).and_then(|number| self.chat(number));
        if let Some(chat) = joined.filter(|chat| chat.is_joined) {
            self.changes.push(Change::Opened(chat.id));
            return;
        }
        if !key.is_empty() {
            self.keys.insert(self.server.case.fold(&name), Secret(key.into()));
        }
        self.command("JOIN", [name.as_str(), key]);
        self.wanted = Some(name);
    }

    /// Leaves a channel.
    pub(crate) fn ask_to_leave(&mut self, name: &str) {
        self.command("PART", [name]);
    }
}
