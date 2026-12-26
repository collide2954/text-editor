//! The lines from the server.

use text_editor_interface::Secret;

use super::{Asked, Batch, DAY, NICK_DELAY, NICK_TRIES, Network, Phase, SECOND, Unsaved};
use crate::chat::{ChatKind, Member, Request};
use crate::history::{Kind, Message, Move, Passed};
use crate::line::Line;
use crate::server::Parameter;
use crate::text::{action, is_request, mentions, plain, plain_name, without_password};
use crate::{Change, time};

/// The time in which the answers of the server belong to the last command of the user.
const REPLY: i64 = 10 * SECOND;
/// The difference between a clock and that of the server before a time is considered wrong.
const WRONG_CLOCK: i64 = 5 * 60 * SECOND;
/// The number of days for which the conversations with people are requested at first.
const DAYS: i64 = 30;
const CONVERSATIONS: usize = 50;
/// The kinds of the batches with stored messages.
const HISTORY: [&str; 3] = ["chathistory", "draft/chathistory-targets", "znc.in/playback"];
/// The number of lines of one batch, which protects the memory from a wrong server.
const LONGEST_BATCH: usize = 5_000;
/// The length of a list of channels in one line.
const LONGEST_LIST: usize = 400;
/// The number of names in the answer to `/names`.
const NAMES: usize = 200;

/// A message with its chat, before it is added.
struct Found {
    chat: u32,
    message: Message,
}

impl Network {
    pub(crate) fn receive(&mut self, line: Line, now: i64) {
        self.last_heard = now;
        self.ping = None;
        self.last_time = self.last_time.max(Some(Self::time(&line, now)));
        if line.command == "BATCH" {
            self.batch(&line, now);
            return;
        }
        if let Some(batch) = line.tag("batch").and_then(|name| self.batches.get_mut(name))
            && HISTORY.contains(&batch.kind.as_str())
        {
            if batch.lines.len() < LONGEST_BATCH {
                batch.lines.push(line);
            }
            return;
        }
        self.handle(&line, now);
    }

    fn batch(&mut self, line: &Line, now: i64) {
        let name = line.param(0);
        if let Some(name) = name.strip_prefix('+') {
            let batch = Batch {
                kind: line.param(1).into(),
                target: line.param(2).into(),
                label: line.tag("label").map(String::from),
                is_end: line.tags.iter().any(|(name, _)| name == "draft/chathistory-end"),
                lines: Vec::new(),
            };
            self.batches.insert(name.into(), batch);
        } else if let Some(name) = name.strip_prefix('-')
            && let Some(batch) = self.batches.remove(name)
        {
            match batch.kind.as_str() {
                "chathistory" | "znc.in/playback" => self.add_history(&batch, now),
                "draft/chathistory-targets" => self.add_conversations(&batch),
                _ => {}
            }
        }
    }

    fn handle(&mut self, line: &Line, now: i64) {
        match line.command.as_str() {
            "PING" => {
                let params: Vec<_> = line.params.iter().map(String::as_str).collect();
                self.urgent("PONG", params);
            }
            "PRIVMSG" | "NOTICE" => self.message(line, now),
            "JOIN" => self.join(line, now),
            "PART" => self.part(line, now),
            "QUIT" => self.quit(line, now),
            "NICK" => self.rename(line, now),
            "KICK" => self.kick(line, now),
            "MODE" => self.mode(line, now),
            "TOPIC" => self.topic(line, now),
            "INVITE" => self.invitation(line, now),
            "AWAY" => self.set_away(line.sender(), !line.params.is_empty()),
            "MARKREAD" => self.marker(line),
            "CAP" => self.cap(line),
            "AUTHENTICATE" => self.authenticate(line),
            "BOUNCER" => self.bouncer(line),
            "ERROR" => {
                let reason = plain(line.last());
                self.end_with(&format!("The server closed the connection. {reason}"), false);
            }
            "FAIL" | "WARN" | "NOTE" => self.report(line, now),
            command if command.len() == 3 && command.bytes().all(|byte| byte.is_ascii_digit()) => {
                self.number(line, now);
            }
            _ => {}
        }
    }

    /// Returns the time of a line that was just sent.
    fn time(line: &Line, now: i64) -> i64 {
        let time = line.tag("time").and_then(time::read);
        time.filter(|time| *time <= now + WRONG_CLOCK).unwrap_or(now)
    }

    fn is_self(&self, nick: &str) -> bool {
        self.server.case.is_same(nick, &self.nick)
    }

    // The messages.

    fn message(&mut self, line: &Line, now: i64) {
        let label = line.tag("label").map(String::from).or_else(|| self.label_of_batch(line));
        let Some(Found { chat, message }) = self.read_message(line, now, None) else { return };
        if message.is_own {
            let (target, text) = (line.param(0), line.param(1));
            let text = action(text).unwrap_or(text);
            let sent = self.confirm(label.as_deref(), target, text);
            self.add_own(sent.unwrap_or(chat), message);
            return;
        }
        self.check_account(line, chat, now);
        self.add(chat, message);
    }

    fn label_of_batch(&self, line: &Line) -> Option<String> {
        self.batches.get(line.tag("batch")?)?.label.clone()
    }

    /// Reads a message. `history` is the chat whose stored messages contain it.
    fn read_message(&mut self, line: &Line, now: i64, history: Option<u32>) -> Option<Found> {
        let (target, text) = (line.param(0), line.param(1));
        let source = line.source.clone().unwrap_or_default();
        if is_request(text) {
            return None;
        }
        let is_notice = line.command == "NOTICE";
        let channel = self.server.channel_of(target).map(String::from);
        let is_for_user = channel.is_none() && self.is_self(target);
        let is_from_server = source.name.is_empty() || source.is_server();
        // Another client of the user has sent it, maybe with an older nick.
        let is_from_other_client = channel.is_none() && !is_for_user && !is_from_server;
        let is_own = self.is_self(&source.name)
            || (is_from_other_client && self.phase == Phase::Online && !target.starts_with('$'));
        let chat = match (history, &channel) {
            (Some(chat), _) => chat,
            (None, Some(channel)) => self.ensure(channel),
            _ if is_from_server => 0,
            _ if is_own => self.ensure(target),
            // A service answers with notices, which are no conversation unless the user started it.
            _ if is_notice => self.find(&source.name).unwrap_or(0),
            _ => self.ensure(&source.name),
        };
        let shown = action(text).unwrap_or(text);
        let hidden = if is_own { without_password(target, shown) } else { None };
        let shown = plain(&hidden.unwrap_or_else(|| shown.into()));
        let is_mention = channel.is_some()
            && !is_own
            && !is_from_server
            && mentions(&shown, &self.nick, self.server.case);
        let kind = match action(text) {
            Some(_) => Kind::Action,
            None if is_notice => Kind::Notice,
            None => Kind::Text,
        };
        if is_own {
            self.remember_source(line);
        }
        let message = Message {
            time: Self::time(line, now),
            sender: plain_name(&source.name),
            kind,
            text: shown,
            is_own,
            is_mention,
            is_unread: !is_own && chat != 0,
            key: line.tag("msgid").map(String::from),
            ..Message::default()
        };
        Some(Found { chat, message })
    }

    /// Remembers the length of the name with which others receive the messages of the user.
    fn remember_source(&mut self, line: &Line) {
        if let Some(source) = &line.source
            && let (Some(user), Some(host)) = (&source.user, &source.host)
            && self.is_self(&source.name)
        {
            self.source_length = Some(source.name.len() + 1 + user.len() + 1 + host.len());
        }
    }

    /// Shows that a person in a conversation has another account than before. It can be another
    /// person with the same nick.
    fn check_account(&mut self, line: &Line, number: u32, now: i64) {
        let has_accounts = self.has("account-tag");
        let Some(chat) = self.chats.get_mut(&number) else { return };
        if !has_accounts || chat.kind != ChatKind::Person || chat.name.is_empty() {
            return;
        }
        let account = line.tag("account").map_or_default(plain_name);
        let old = chat.account.replace(account.clone());
        let name = plain_name(&chat.name);
        let text = match old {
            Some(old) if old != account && account.is_empty() => format!("{name} is not logged in"),
            Some(old) if old != account => format!("{name} is logged in as {account}"),
            _ => return,
        };
        self.event(number, now, text);
    }

    // The stored messages.

    fn add_history(&mut self, batch: &Batch, now: i64) {
        // A bouncer without requests for messages sends those of all chats.
        let number = match self.find(&batch.target) {
            Some(number) => number,
            None if self.has_history() => return,
            None => self.ensure(&batch.target),
        };
        let count = batch.lines.len();
        let is_text = |line: &&Line| {
            // Ergo writes the joins as messages of this name.
            matches!(line.command.as_str(), "PRIVMSG" | "NOTICE") && line.sender() != "HistServ"
        };
        let times = batch.lines.iter().filter_map(|line| line.tag("time").and_then(time::read));
        let first = times.min();
        let mut messages = Vec::new();
        for line in batch.lines.iter().filter(is_text) {
            let found = self.read_message(line, now, Some(number));
            messages.extend(found.map(|found| found.message));
        }
        let has_marker = self.has("draft/read-marker");
        let Some(chat) = self.chats.get_mut(&number) else { return };
        let request = chat.request.take();
        let is_new = match request {
            // Without a read position, the first messages of a channel are no news.
            Some(Request::Latest { is_first: true, .. }) => has_marker,
            Some(Request::Older) => false,
            _ => true,
        };
        if let (Some(Request::Latest { limit, .. }), Some(first)) = (request, first) {
            // There can be others between the known messages and a full answer.
            let has_gap = count >= limit && chat.history.newest().is_some_and(|last| last < first);
            if has_gap {
                chat.history.remove_before(first);
                chat.oldest = None;
            }
        }
        let is_older = first.is_some_and(|first| chat.oldest.is_none_or(|oldest| first < oldest));
        chat.oldest = chat.oldest.into_iter().chain(first).min();
        let added = chat.history.insert(messages, is_new);
        let (id, is_request) = (chat.id, request == Some(Request::Older));
        if is_request && (batch.is_end || !is_older) {
            chat.history.set_start();
        } else if is_request && added == 0 && self.load_older(number) {
            // None of the lines is shown, so the user still waits for older messages.
            return;
        }
        self.changes.extend([Change::History(id), Change::List]);
    }

    fn add_conversations(&mut self, batch: &Batch) {
        for line in &batch.lines {
            let (name, last) = (line.param(1), time::read(line.param(2)));
            if self.server.is_channel(name) || line.command != "CHATHISTORY" {
                continue;
            }
            let number = self.ensure(name);
            let newest = self.chat(number).and_then(|chat| chat.history.newest());
            if number != 0 && (newest.is_none() || last > newest) {
                self.request_newest(number, true);
            }
        }
    }

    fn marker(&mut self, line: &Line) {
        let Some(number) = self.find(line.param(0)) else { return };
        let time = line.param(1).strip_prefix("timestamp=").and_then(time::read);
        if let (Some(time), Some(chat)) = (time, self.chats.get_mut(&number))
            && chat.history.see_time(time)
        {
            self.changes.push(Change::List);
        }
    }

    // The people and the channels.

    fn join(&mut self, line: &Line, now: i64) {
        let nick = line.sender().to_owned();
        for name in line.param(0).split(',') {
            let number = self.ensure(name);
            if !self.is_self(&nick) {
                self.enter(number, &nick, Self::time(line, now));
                continue;
            }
            self.remember_source(line);
            self.start_channel(number, now);
        }
    }

    fn start_channel(&mut self, number: u32, now: i64) {
        let has_history = self.has_history() || self.is_bouncer();
        let Some(chat) = self.chats.get_mut(&number) else { return };
        if number == 0 {
            return;
        }
        chat.is_joined = true;
        chat.has_old_names = true;
        chat.members.clear();
        let has_gap = !chat.history.is_empty() && !has_history;
        let (id, name) = (chat.id, chat.name.clone());
        self.store_channel(&name, true);
        if self.wanted.as_ref().is_some_and(|wanted| self.server.case.is_same(wanted, &name)) {
            self.wanted = None;
            self.changes.push(Change::Opened(id));
        }
        if has_gap {
            self.event(number, now, "You were not in the channel. Messages can be missing here.");
        }
        self.request_newest(number, true);
        self.changes.push(Change::List);
    }

    /// Records the channels of the user, to join them again in the next run.
    fn store_channel(&mut self, name: &str, is_joined: bool) {
        if self.is_bouncer() {
            return;
        }
        let case = self.server.case;
        let place = self.settings.channels.iter().position(|own| case.is_same(own, name));
        match (place, is_joined) {
            (None, true) => self.settings.channels.push(name.into()),
            (Some(place), false) => drop(self.settings.channels.remove(place)),
            _ => return,
        }
        self.unsaved.insert(Unsaved::Settings);
    }

    fn enter(&mut self, number: u32, nick: &str, time: i64) {
        let Some(chat) = self.chats.get_mut(&number) else { return };
        if chat.kind == ChatKind::Channel {
            let member = Member { nick: plain_name(nick), ..Member::default() };
            chat.members.insert(self.server.case.fold(nick), member);
            self.pass(number, time, Move::Joined(plain_name(nick)));
        }
    }

    fn pass(&mut self, number: u32, time: i64, change: Move) {
        let Some(chat) = self.chats.get_mut(&number) else { return };
        match chat.history.pass(time, change) {
            Some(Passed::Changed(message)) => {
                self.changes.push(Change::Message { chat: chat.id, message });
            }
            Some(Passed::Removed(message)) => {
                self.changes.push(Change::Removed { chat: chat.id, message });
            }
            None => {}
        }
    }

    fn part(&mut self, line: &Line, now: i64) {
        let nick = line.sender().to_owned();
        let reason = if line.params.len() > 1 { plain(line.param(1)) } else { String::new() };
        for name in line.param(0).split(',') {
            let Some(number) = self.find(name) else { continue };
            if self.is_self(&nick) {
                self.store_channel(name, false);
                self.exit(number);
            } else {
                self.leave_channel(number, &nick, &reason, Self::time(line, now));
            }
        }
    }

    /// Records that the user is not in a channel anymore.
    fn exit(&mut self, number: u32) {
        if let Some(chat) = self.chats.get_mut(&number) {
            chat.is_joined = false;
            chat.members.clear();
            self.changes.push(Change::List);
        }
    }

    fn leave_channel(&mut self, number: u32, nick: &str, reason: &str, time: i64) {
        let folded = self.server.case.fold(nick);
        let Some(chat) = self.chats.get_mut(&number) else { return };
        if chat.members.remove(&folded).is_some() {
            let change = Move::Left { nick: plain_name(nick), reason: reason.into() };
            self.pass(number, time, change);
        }
    }

    /// Returns the channels of a person, and the conversation with them.
    fn chats_with(&self, nick: &str) -> Vec<u32> {
        let folded = self.server.case.fold(nick);
        let conversation = self.find(nick);
        let is_there = |number: &u32| {
            let chat = self.chats.get(number);
            conversation == Some(*number)
                || chat.is_some_and(|chat| chat.members.contains_key(&folded))
        };
        self.chats.keys().copied().filter(is_there).collect()
    }

    fn quit(&mut self, line: &Line, now: i64) {
        let nick = line.sender().to_owned();
        if self.is_self(&nick) {
            return;
        }
        let reason = plain(line.last());
        for number in self.chats_with(&nick) {
            self.leave_channel(number, &nick, &reason, Self::time(line, now));
        }
        self.set_away(&nick, false);
        if self.server.case.is_same(&nick, &self.settings.nick) && !self.is_self(&nick) {
            self.next_nick = Some((now, NICK_TRIES));
        }
    }

    fn rename(&mut self, line: &Line, now: i64) {
        let (old, new) = (line.sender().to_owned(), line.param(0).to_owned());
        let is_self = self.is_self(&old);
        let time = Self::time(line, now);
        let (old_key, new_key) = (self.server.case.fold(&old), self.server.case.fold(&new));
        for number in self.chats_with(&old) {
            let Some(chat) = self.chats.get_mut(&number) else { continue };
            if let Some(mut member) = chat.members.remove(&old_key) {
                member.nick = plain_name(&new);
                chat.members.insert(new_key.clone(), member);
            } else if self.numbers.contains_key(&new_key) && old_key != new_key {
                // Two conversations never become one.
                continue;
            } else {
                chat.name.clone_from(&new);
                self.numbers.remove(&old_key);
                self.numbers.insert(new_key.clone(), number);
            }
            let change = Move::Renamed { from: plain_name(&old), to: plain_name(&new) };
            if !is_self {
                self.pass(number, time, change);
            }
        }
        if is_self {
            self.nick.clone_from(&new);
            self.source_length = None;
            if self.server.case.is_same(&new, &self.settings.nick) {
                self.next_nick = None;
            }
            self.event(0, time, format!("Your nick is {}", plain_name(&new)));
        }
        self.changes.push(Change::List);
    }

    fn kick(&mut self, line: &Line, now: i64) {
        let Some(number) = self.find(line.param(0)) else { return };
        let (by, nick) = (plain_name(line.sender()), line.param(1).to_owned());
        let is_self = self.is_self(&nick);
        let reason = plain(line.param(2));
        let reason = if reason.is_empty() || reason == nick || reason == by {
            String::new()
        } else {
            format!(": {reason}")
        };
        let name = if is_self { "you".into() } else { plain_name(&nick) };
        if is_self {
            self.exit(number);
        } else if let Some(chat) = self.chats.get_mut(&number) {
            chat.members.remove(&self.server.case.fold(&nick));
        }
        let mut message =
            Message::event(Self::time(line, now), format!("{by} removed {name}{reason}"));
        message.is_mention = is_self;
        message.is_unread = is_self;
        self.add(number, message);
    }

    fn mode(&mut self, line: &Line, now: i64) {
        let Some(number) = self.find(line.param(0)) else {
            let modes = line.params.get(1..).unwrap_or_default().join(" ");
            self.event(0, now, format!("Your mode is {}", plain(&modes)));
            return;
        };
        let mut params = line.params.iter().skip(2);
        let mut is_set = true;
        let mut is_shown = false;
        for mode in line.param(1).chars() {
            if matches!(mode, '+' | '-') {
                is_set = mode == '+';
                continue;
            }
            let param = match self.server.parameter(mode) {
                Parameter::Always => params.next(),
                Parameter::WhenSet if is_set => params.next(),
                Parameter::WhenSet | Parameter::Never => None,
            };
            let (Some(sign), Some(nick)) = (self.server.sign(mode), param) else {
                is_shown = true;
                continue;
            };
            // In many channels, each person who joins receives the right to speak.
            is_shown |= sign != '+' || self.is_self(nick);
            let key = self.server.case.fold(nick);
            let member = self.chats.get_mut(&number).and_then(|chat| chat.members.get_mut(&key));
            if let Some(member) = member {
                member.signs = self.server.with_sign(&member.signs, sign, is_set);
            }
        }
        if is_shown {
            let by = plain_name(line.sender());
            let modes = plain(&line.params.get(1..).unwrap_or_default().join(" "));
            self.event(number, Self::time(line, now), format!("{by} set the mode {modes}"));
        }
    }

    fn topic(&mut self, line: &Line, now: i64) {
        let Some(number) = self.find(line.param(0)) else { return };
        let topic = plain(line.param(1));
        let by = plain_name(line.sender());
        let text = if topic.is_empty() {
            format!("{by} removed the topic")
        } else {
            format!("{by} changed the topic to: {topic}")
        };
        self.set_topic(number, topic);
        self.event(number, Self::time(line, now), text);
    }

    fn set_topic(&mut self, number: u32, topic: String) {
        if let Some(chat) = self.chats.get_mut(&number) {
            chat.topic = topic;
            self.changes.push(Change::List);
        }
    }

    fn invitation(&mut self, line: &Line, now: i64) {
        let (nick, channel) = (line.param(0), plain_name(line.param(1)));
        let by = plain_name(line.sender());
        let time = Self::time(line, now);
        if self.is_self(nick) {
            let text = format!("{by} invites you to {channel}");
            let message =
                Message { is_mention: true, is_unread: true, ..Message::event(time, text) };
            self.add(0, message);
        } else if let Some(number) = self.find(line.param(1)) {
            self.event(number, time, format!("{by} invited {}", plain_name(nick)));
        }
    }

    fn set_away(&mut self, nick: &str, is_away: bool) {
        let folded = self.server.case.fold(nick);
        for number in self.chats_with(nick) {
            let Some(chat) = self.chats.get_mut(&number) else { continue };
            if let Some(member) = chat.members.get_mut(&folded) {
                member.is_away = is_away;
            } else if chat.is_away != is_away {
                chat.is_away = is_away;
                self.changes.push(Change::List);
            }
        }
    }

    // The other answers of the server.

    fn bouncer(&mut self, line: &Line) {
        // The connection for one network receives the list of all networks too.
        if line.param(0) != "NETWORK" || self.is_for_one_network() {
            return;
        }
        let attributes = Some(line.param(2)).filter(|attributes| *attributes != "*");
        self.found.push((line.param(1).into(), attributes.map(String::from)));
    }

    /// Shows a standard reply, such as `FAIL JOIN NEED_REGISTRATION #rust :Log in first`.
    fn report(&mut self, line: &Line, now: i64) {
        let reason = plain(line.last());
        let label = line.tag("label").map(String::from);
        let context = line.params.get(2..line.params.len().saturating_sub(1)).unwrap_or_default();
        let chat = context.iter().find_map(|param| self.find(param));
        match line.param(0) {
            "CHATHISTORY" => {
                // Without the reason, the user would wait for the messages.
                let waiting = self.chats.values_mut().filter(|chat| chat.request.is_some());
                let is_named = |chat: &str| context.iter().any(|param| param == chat);
                for chat in waiting {
                    if is_named(&chat.name) || context.is_empty() || context.len() == 1 {
                        chat.request = None;
                        self.changes.push(Change::History(chat.id));
                    }
                }
                self.event(chat.unwrap_or(0), now, format!("No older messages. {reason}"));
            }
            "BOUNCER" => self.end_with(&reason, true),
            command => {
                let target = context.first().map_or("", String::as_str);
                let is_message = matches!(command, "PRIVMSG" | "NOTICE");
                if is_message && self.refuse(label.as_deref(), target, &reason) {
                    return;
                }
                let place = chat.unwrap_or_else(|| self.place_of_answer(now));
                self.event(place, now, reason);
            }
        }
    }

    /// Whether the user has asked for this list. The server also sends it after a join.
    fn asks(&mut self, list: Asked) -> bool {
        self.asked.take_if(|asked| *asked == list).is_some()
    }

    /// Returns the chat of the last command if it is not too old, and otherwise the messages of the
    /// server.
    fn place_of_answer(&self, now: i64) -> u32 {
        let origin = self.origin.filter(|(_, since)| now < since + REPLY);
        origin.map_or(0, |(chat, _)| chat)
    }

    fn number(&mut self, line: &Line, now: i64) {
        let number: u16 = line.command.parse().unwrap_or_default();
        let second = line.param(1).to_owned();
        match number {
            1 => {
                self.nick = line.param(0).into();
                self.event(0, now, plain(line.last()));
            }
            // The message of the day is not shown again after each new connection.
            372 if self.heard_before.is_none() => {
                self.event(0, now, plain(line.last()).trim_start_matches("- "));
            }
            5 => self.properties(line),
            // The program of the server, the number of users, the ends of lists, and the text after a
            // login.
            2..=4
            | 250..=255
            | 265
            | 266
            | 315
            | 318
            | 323
            | 329
            | 333
            | 369
            | 372
            | 375
            | 900
            | 901 => {}
            376 | 422 => self.go_online(now),
            221 => self.event(0, now, format!("Your mode is {}", plain(&second))),
            301 => {
                self.set_away(&second, true);
                let name = plain_name(&second);
                let place = self.find(&second).unwrap_or_else(|| self.place_of_answer(now));
                self.event(place, now, format!("{name} is away: {}", plain(line.last())));
            }
            305 | 306 => {
                self.is_away = number == 306;
                self.changes.push(Change::List);
            }
            331 | 332 => {
                let topic = if number == 331 { String::new() } else { plain(line.last()) };
                let chat = self.find(&second);
                if self.asks(Asked::Topic) {
                    let place = chat.unwrap_or_else(|| self.place_of_answer(now));
                    let is_empty = topic.is_empty();
                    let text = if is_empty { "There is no topic" } else { "The topic is: " };
                    self.event(place, now, format!("{text}{topic}"));
                }
                if let Some(chat) = chat {
                    self.set_topic(chat, topic);
                }
            }
            353 => self.names(line),
            366 => self.end_of_names(&second, now),
            401 | 403 | 404 | 407 | 413 | 414 | 415 | 477 | 482 | 486 | 489 | 492 | 531 => {
                let reason = plain(line.last());
                let label = line.tag("label").map(String::from);
                if !self.refuse(label.as_deref(), &second, &reason) {
                    self.answer(line, now);
                }
            }
            433 | 436 | 437 if self.phase == Phase::Registering => self.nick_is_taken(),
            433 | 436 | 437 if self.next_nick.is_some() => {}
            432 if self.phase == Phase::Registering => {
                self.end_with("The server does not accept this nick", true);
            }
            464 | 465 if self.phase == Phase::Registering => {
                self.end_with(&plain(line.last()), true);
            }
            903 | 907 => self.end_negotiation(),
            902 | 904 | 905 | 906 | 908 => {
                if self.phase == Phase::Registering {
                    let reason = plain(line.last());
                    self.end_with(&format!("The login does not work. {reason}"), true);
                }
            }
            _ => self.answer(line, now),
        }
    }

    /// Shows an answer without a special meaning, such as those of `/whois`.
    fn answer(&mut self, line: &Line, now: i64) {
        let Some((last, middle)) = line.params.get(1..).and_then(<[String]>::split_last) else {
            return;
        };
        let text = match middle {
            [] => plain(last),
            _ => format!("{}: {}", plain(&middle.join(" ")), plain(last)),
        };
        let is_error = line.command.starts_with(['4', '5']);
        let chat = self.find(line.param(1)).filter(|_| is_error);
        let place = chat.unwrap_or_else(|| self.place_of_answer(now));
        self.event(place, now, text);
    }

    fn properties(&mut self, line: &Line) {
        let items = line.params.get(1..line.params.len().saturating_sub(1)).unwrap_or_default();
        let mut has_new_case = false;
        for item in items {
            has_new_case |= self.server.read(item);
        }
        if has_new_case {
            self.sort_names();
        }
        self.outbox.is_limited = !self.server.has_safe_rate && !self.is_bouncer();
    }

    fn names(&mut self, line: &Line) {
        let Some(number) = self.find(line.param(2)) else { return };
        let Some(chat) = self.chats.get_mut(&number) else { return };
        if std::mem::take(&mut chat.has_old_names) {
            chat.members.clear();
        }
        for item in line.param(3).split_ascii_whitespace() {
            let (signs, nick) = self.server.member(item);
            let nick = nick.split('!').next().unwrap_or(nick);
            let key = self.server.case.fold(nick);
            let is_away = chat.members.get(&key).is_some_and(|member| member.is_away);
            let member = Member { nick: plain_name(nick), signs: signs.into(), is_away };
            chat.members.insert(key, member);
        }
    }

    fn end_of_names(&mut self, name: &str, now: i64) {
        let is_asked = self.asks(Asked::Names);
        let Some(number) = self.find(name) else { return };
        let Some(chat) = self.chats.get_mut(&number) else { return };
        chat.has_old_names = true;
        self.changes.push(Change::List);
        if is_asked {
            let count = chat.members.len();
            let first = |member: &Member| member.signs.chars().next().map(String::from);
            let names = chat.members().take(NAMES);
            let names: Vec<_> = names
                .map(|member| format!("{}{}", first(member).unwrap_or_default(), member.nick))
                .collect();
            let more = if count > NAMES { " and others" } else { "" };
            let people = if count == 1 { "person" } else { "people" };
            self.event(number, now, format!("{count} {people}: {}{more}", names.join(", ")));
        }
    }

    /// Continues after the server has completed the registration.
    fn go_online(&mut self, now: i64) {
        if self.phase != Phase::Registering {
            return;
        }
        self.phase = Phase::Online;
        self.outbox.is_limited = !self.server.has_safe_rate && !self.is_bouncer();
        self.changes.push(Change::List);
        self.announce_presence();
        if self.has("znc.in/playback") {
            let since = self.heard_before.unwrap_or(0) / SECOND;
            self.late("PRIVMSG", ["*playback", format!("play * {since}").as_str()]);
        }
        if self.is_bouncer() {
            let is_told = self.has("soju.im/bouncer-networks-notify") || self.is_for_one_network();
            if self.has("soju.im/bouncer-networks") && !is_told {
                self.late("BOUNCER", ["LISTNETWORKS"]);
            }
        } else {
            self.join_channels();
            if !self.server.case.is_same(&self.nick, &self.settings.nick) {
                self.next_nick = Some((now + NICK_DELAY, NICK_TRIES));
            }
        }
        if self.has_history() {
            let since = self.heard_before.unwrap_or(now - DAYS * DAY);
            let point = |time| format!("timestamp={}", time::written(time));
            let (until, since) = (point(now + DAY), point(since));
            let count = self.page(CONVERSATIONS).to_string();
            let params = ["TARGETS", until.as_str(), since.as_str(), count.as_str()];
            self.late("CHATHISTORY", params);
        }
    }

    fn join_channels(&mut self) {
        let mut lists = vec![String::new()];
        for name in &self.settings.channels {
            if let Some(Secret(key)) = self.keys.get(&self.server.case.fold(name)) {
                self.outbox.late(Line::new("JOIN", [name.as_str(), key.as_str()]));
                continue;
            }
            if lists.last().is_none_or(|last| last.len() + name.len() > LONGEST_LIST) {
                lists.push(String::new());
            }
            if let Some(last) = lists.last_mut() {
                let mark = if last.is_empty() { "" } else { "," };
                last.push_str(mark);
                last.push_str(name);
            }
        }
        for list in lists.iter().filter(|list| !list.is_empty()) {
            self.outbox.late(Line::new("JOIN", [list.as_str()]));
        }
    }
}
