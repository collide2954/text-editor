//! One connection to a server or a bouncer: what it knows, and what it sends.

mod command;
mod completion;
mod receive;
mod registration;
mod send;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use text_editor_interface::Secret;

use crate::chat::{Chat, ChatId, ChatKind, NetworkId, Request};
use crate::history::{Message, MessageId};
use crate::line::{Line, read_tags};
use crate::outbox::Outbox;
use crate::server::Server;
use crate::settings::Settings;
use crate::{Change, SendId, time};
use registration::Caps;
use send::Part;

pub use command::COMMANDS;
pub(crate) use command::Said;
pub use completion::Completion;

const SECOND: i64 = 1_000;
const DAY: i64 = 24 * 60 * 60 * SECOND;
/// The time without a line after which the client checks the connection.
const IDLE: i64 = 60 * SECOND;
/// The time for the answer.
const ANSWER: i64 = 30 * SECOND;
/// The time for the registration, in which the server can ask other servers for the login.
const REGISTRATION: i64 = 60 * SECOND;
/// The delay between two attempts to get the nick of the settings.
const NICK_DELAY: i64 = 30 * SECOND;
const NICK_TRIES: u32 = 10;
/// The number of old messages in one request.
const PAGE: usize = 100;
/// The number of messages that are requested after the connection was lost.
const CATCH_UP: usize = 500;
/// The number of chats of a network. A stranger can open one with each nick.
const MOST_CHATS: usize = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Offline,
    Registering,
    Online,
}

/// A list that the user has asked for with a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    Topic,
    Names,
}

/// Something that the host has to save.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Unsaved {
    Settings,
    Positions,
}

/// The reason for which the client closes a connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct End {
    pub(crate) reason: String,
    /// Whether another attempt would fail too until the user changes something.
    pub(crate) is_final: bool,
}

/// A network that a bouncer is connected to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Upstream {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) is_online: bool,
    pub(crate) error: String,
}

impl Upstream {
    /// Applies the attributes that the bouncer has sent.
    pub(crate) fn update(&mut self, attributes: &str) {
        for (name, value) in read_tags(attributes) {
            match name.as_str() {
                "name" => self.name = value,
                "state" => self.is_online = value == "connected",
                "error" => self.error = value,
                _ => {}
            }
        }
    }
}

/// The lines of a request for old messages, which are only complete together.
#[derive(Debug)]
struct Batch {
    kind: String,
    target: String,
    /// The number of the message that the batch answers.
    label: Option<String>,
    is_end: bool,
    lines: Vec<Line>,
}

#[derive(Debug)]
pub(crate) struct Network {
    pub(crate) id: NetworkId,
    pub(crate) settings: Settings,
    /// The network of `soju` that the connection is for.
    pub(crate) upstream: Option<Upstream>,
    pub(crate) phase: Phase,
    caps: Caps,
    pub(crate) server: Server,
    pub(crate) nick: String,
    /// The length of the nick, the user name and the host of the user in the lines of the server.
    source_length: Option<usize>,
    pub(crate) is_away: bool,
    away_message: Option<String>,
    /// Whether a window is open.
    is_watched: bool,
    pub(crate) chats: BTreeMap<u32, Chat>,
    /// The numbers of the chats by their names in lower case.
    numbers: BTreeMap<String, u32>,
    next_number: u32,
    batches: BTreeMap<String, Batch>,
    outbox: Outbox,
    parts: VecDeque<Part>,
    next_part: u64,
    /// The lines that the host has not written yet, with the numbers of their messages.
    writing: VecDeque<Option<u64>>,
    started_at: i64,
    last_heard: i64,
    /// The time of the last line before this connection, by the clock of the server.
    heard_before: Option<i64>,
    last_time: Option<i64>,
    ping: Option<i64>,
    /// The chat of the last command, which shows the answers of the server.
    origin: Option<(u32, i64)>,
    asked: Option<Asked>,
    /// The keys of channels, to join them again after the connection was lost.
    keys: BTreeMap<String, Secret>,
    next_nick: Option<(i64, u32)>,
    /// The channel or the person that the user has asked for, and that is shown when it is ready.
    pub(crate) wanted: Option<String>,
    /// The read positions from the last run, for chats that do not exist yet.
    pub(crate) positions: BTreeMap<String, i64>,
    pub(crate) unsaved: BTreeSet<Unsaved>,
    /// The changes in the list of the networks of a bouncer. A network without attributes is gone.
    pub(crate) found: Vec<(String, Option<String>)>,
    pub(crate) changes: Vec<Change>,
    pub(crate) end: Option<End>,
}

impl Network {
    pub(crate) fn new(id: NetworkId, settings: Settings, is_watched: bool) -> Self {
        let server = Chat::new(ChatId { network: id, number: 0 }, ChatKind::Server, String::new());
        Self {
            id,
            nick: settings.nick.clone(),
            settings,
            upstream: None,
            phase: Phase::Offline,
            caps: Caps::default(),
            server: Server::default(),
            source_length: None,
            is_away: false,
            away_message: None,
            is_watched,
            chats: BTreeMap::from([(0, server)]),
            numbers: BTreeMap::new(),
            next_number: 1,
            batches: BTreeMap::new(),
            outbox: Outbox::new(0),
            parts: VecDeque::new(),
            next_part: 1,
            writing: VecDeque::new(),
            started_at: 0,
            last_heard: 0,
            heard_before: None,
            last_time: None,
            ping: None,
            origin: None,
            asked: None,
            keys: BTreeMap::new(),
            next_nick: None,
            wanted: None,
            positions: BTreeMap::new(),
            unsaved: BTreeSet::new(),
            found: Vec::new(),
            changes: Vec::new(),
            end: None,
        }
    }

    /// Prepares for a new connection.
    fn reset(&mut self, now: i64) {
        self.server = Server::default();
        self.batches.clear();
        self.outbox = Outbox::new(now);
        self.writing.clear();
        self.source_length = None;
        self.is_away = false;
        self.started_at = now;
        self.last_heard = now;
        self.heard_before = self.last_time;
        self.ping = None;
        self.next_nick = None;
        self.end = None;
    }

    /// Records that the connection is closed.
    pub(crate) fn lose(&mut self) {
        self.phase = Phase::Offline;
        for chat in self.chats.values_mut() {
            chat.request = None;
            chat.is_away = false;
            chat.members.clear();
            chat.is_joined = chat.kind != ChatKind::Channel;
        }
        self.lose_parts();
        self.outbox = Outbox::new(self.started_at);
        self.writing.clear();
        self.wanted = None;
        self.is_away = false;
        self.changes.push(Change::List);
    }

    /// Whether the server stores the channels of the user itself.
    pub(crate) fn is_bouncer(&self) -> bool {
        self.upstream.is_some()
            || self.server.bouncer_network.is_some()
            || self.has("soju.im/bouncer-networks")
            || self.is_znc()
    }

    /// Whether the connection to the bouncer is for a single network, by the login or by this client.
    fn is_for_one_network(&self) -> bool {
        self.upstream.is_some() || self.server.bouncer_network.is_some()
    }

    fn urgent<'a>(&mut self, command: &str, params: impl IntoIterator<Item = &'a str>) {
        self.outbox.urgent(Line::new(command, params));
    }

    fn late<'a>(&mut self, command: &str, params: impl IntoIterator<Item = &'a str>) {
        self.outbox.late(Line::new(command, params));
    }

    /// Returns the next line for the server, if one can be sent now.
    pub(crate) fn pop(&mut self, now: i64) -> Option<Line> {
        if self.phase == Phase::Online && self.outbox.next(now).is_none() {
            self.send_positions();
        }
        let (line, part) = self.outbox.pop(now)?;
        self.writing.push_back(part);
        Some(line)
    }

    fn send_positions(&mut self) {
        for chat in self.chats.values_mut() {
            if let Some(position) = chat.unsent_position.take() {
                let position = format!("timestamp={}", time::written(position));
                self.outbox.late(Line::new("MARKREAD", [chat.name.as_str(), position.as_str()]));
            }
        }
    }

    /// Records that the host has written the oldest line.
    pub(crate) fn written(&mut self, now: i64) {
        if let Some(Some(part)) = self.writing.pop_front() {
            self.part_is_written(part, now);
        }
    }

    /// Does what is due at this time.
    pub(crate) fn tick(&mut self, now: i64) {
        match self.phase {
            Phase::Offline => return,
            Phase::Registering => {
                if now >= self.started_at + REGISTRATION {
                    self.end_with("The server did not complete the registration", false);
                }
                return;
            }
            Phase::Online => {}
        }
        match self.ping {
            Some(ping) if now >= ping + ANSWER => {
                self.end_with("The server does not answer", false);
            }
            None if now >= self.last_heard + IDLE => {
                self.ping = Some(now);
                self.urgent("PING", [now.to_string().as_str()]);
            }
            _ => {}
        }
        if let Some((at, tries)) = self.next_nick
            && now >= at
        {
            self.next_nick = (tries > 1).then(|| (now + NICK_DELAY, tries - 1));
            let nick = self.settings.nick.clone();
            self.late("NICK", [nick.as_str()]);
        }
        self.end_old_parts(now);
    }

    /// Returns the next time for [`Self::tick`] or [`Self::pop`].
    pub(crate) fn next_tick(&self, now: i64) -> Option<i64> {
        let times = match self.phase {
            Phase::Offline => return None,
            Phase::Registering => [Some(self.started_at + REGISTRATION), None, None, None],
            Phase::Online => {
                let ping = self.ping.map_or(self.last_heard + IDLE, |ping| ping + ANSWER);
                let has_position =
                    || self.chats.values().any(|chat| chat.unsent_position.is_some());
                let position = has_position().then_some(now);
                [Some(ping), self.next_nick.map(|(at, _)| at), self.end_of_parts(), position]
            }
        };
        times.into_iter().chain([self.outbox.next(now)]).flatten().min()
    }

    /// Records whether a window is open. A bouncer can show the user as away without one.
    pub(crate) fn watch(&mut self, is_watched: bool) {
        self.is_watched = is_watched;
        if self.phase == Phase::Online {
            self.announce_presence();
        }
    }

    fn announce_presence(&mut self) {
        if let Some(message) = self.away_message.clone() {
            self.late("AWAY", [message.as_str()]);
        } else if self.has("draft/pre-away") {
            // A star means that the user did not write the message.
            self.late("AWAY", (!self.is_watched).then_some("*"));
        }
    }

    // The chats.

    pub(crate) fn chat(&self, number: u32) -> Option<&Chat> {
        self.chats.get(&number)
    }

    pub(crate) fn find(&self, name: &str) -> Option<u32> {
        self.numbers.get(&self.server.case.fold(name)).copied()
    }

    /// Returns the number of a chat, which is created if it does not exist.
    fn ensure(&mut self, name: &str) -> u32 {
        if let Some(number) = self.find(name) {
            return number;
        }
        if self.chats.len() >= MOST_CHATS || name.is_empty() {
            return 0;
        }
        let is_channel = self.server.is_channel(name);
        let kind = if is_channel { ChatKind::Channel } else { ChatKind::Person };
        let number = self.next_number;
        self.next_number += 1;
        let mut chat = Chat::new(ChatId { network: self.id, number }, kind, name.into());
        let folded = self.server.case.fold(name);
        if let Some(position) = self.positions.get(&folded) {
            chat.history.see_time(*position);
        }
        self.chats.insert(number, chat);
        self.numbers.insert(folded, number);
        if !is_channel && self.phase == Phase::Online && self.has("draft/read-marker") {
            // The server sends the position of a channel without a request.
            self.late("MARKREAD", [name]);
        }
        self.changes.push(Change::List);
        number
    }

    /// Opens a conversation with a person.
    pub(crate) fn talk(&mut self, nick: &str) -> u32 {
        let number = self.ensure(nick);
        self.request_newest(number, false);
        number
    }

    /// Removes a chat with its messages.
    pub(crate) fn remove(&mut self, number: u32) {
        if number == 0 {
            return;
        }
        if let Some(chat) = self.chats.remove(&number) {
            self.numbers.retain(|_, own| *own != number);
            self.changes.push(Change::Gone(chat.id));
            self.changes.push(Change::List);
        }
    }

    /// Calculates the names in lower case again, after the server has announced its rule.
    fn sort_names(&mut self) {
        let numbers = self.chats.values().filter(|chat| chat.kind != ChatKind::Server);
        self.numbers =
            numbers.map(|chat| (self.server.case.fold(&chat.name), chat.id.number)).collect();
        for chat in self.chats.values_mut() {
            chat.sort_members(&self.server);
        }
    }

    /// Marks the messages of a chat as read.
    pub(crate) fn see(&mut self, number: u32, up_to: MessageId) {
        let has_marker = self.has("draft/read-marker");
        let Some(chat) = self.chats.get_mut(&number) else { return };
        let Some(position) = chat.history.see(up_to) else { return };
        match chat.kind {
            ChatKind::Server => {}
            _ if has_marker => chat.unsent_position = Some(position),
            _ => {
                self.unsaved.insert(Unsaved::Positions);
            }
        }
        self.changes.push(Change::List);
    }

    /// Returns the read positions that the server does not store.
    pub(crate) fn new_positions(&self) -> BTreeMap<String, i64> {
        if self.has("draft/read-marker") {
            return BTreeMap::new();
        }
        let chats = self.numbers.iter().filter_map(|(name, number)| {
            Some((name.clone(), self.chat(*number)?.history.read_up_to()?))
        });
        chats.collect()
    }

    /// Requests older messages. Returns whether they follow.
    pub(crate) fn load_older(&mut self, number: u32) -> bool {
        let Some(chat) = self.chats.get(&number) else { return false };
        if chat.request.is_some() {
            return true;
        }
        let can_load = self.has_history() && chat.kind != ChatKind::Server;
        if !can_load || chat.history.is_start() || !chat.history.has_room() {
            return false;
        }
        let name = chat.name.clone();
        let oldest = [chat.oldest, chat.history.oldest()].into_iter().flatten().min();
        let (command, before) = match oldest {
            Some(oldest) => ("BEFORE", format!("timestamp={}", time::written(oldest))),
            None => ("LATEST", "*".into()),
        };
        let limit = self.page(PAGE).to_string();
        self.late("CHATHISTORY", [command, name.as_str(), before.as_str(), limit.as_str()]);
        self.set_request(number, Request::Older);
        true
    }

    /// Requests the newest messages, or those after the known ones.
    fn request_newest(&mut self, number: u32, has_new: bool) {
        let Some(chat) = self.chats.get(&number) else { return };
        let newest = chat.history.newest();
        let is_known = newest.is_some() && !has_new;
        if !self.has_history() || chat.request.is_some() || is_known {
            return;
        }
        let name = chat.name.clone();
        let (after, limit) = match newest {
            Some(newest) => (format!("timestamp={}", time::written(newest)), self.page(CATCH_UP)),
            None => ("*".into(), self.page(PAGE)),
        };
        let count = limit.to_string();
        self.late("CHATHISTORY", ["LATEST", name.as_str(), after.as_str(), count.as_str()]);
        self.set_request(number, Request::Latest { limit, is_first: newest.is_none() });
    }

    fn set_request(&mut self, number: u32, request: Request) {
        if let Some(chat) = self.chats.get_mut(&number) {
            chat.request = Some(request);
        }
    }

    fn has_history(&self) -> bool {
        self.phase == Phase::Online && self.has("draft/chathistory")
    }

    /// Returns the number of messages for a request, which the server can limit.
    fn page(&self, count: usize) -> usize {
        self.server.history.map_or(count, |most| most.min(count))
    }

    // The messages.

    fn add(&mut self, number: u32, message: Message) {
        let Some(chat) = self.chats.get_mut(&number) else { return };
        let is_news = message.is_unread;
        if let Some(message) = chat.history.add(message) {
            self.changes.push(Change::Message { chat: chat.id, message });
            if is_news {
                self.changes.push(Change::List);
            }
        }
    }

    /// Adds a row that describes something.
    fn event(&mut self, number: u32, time: i64, text: impl Into<String>) {
        self.add(number, Message::event(time, text.into()));
    }

    /// Adds a row about the connection to the messages of the server.
    pub(crate) fn note(&mut self, text: &str) {
        let time = self.last_heard;
        self.event(0, time, text);
    }

    fn sent(&mut self, id: SendId) {
        self.changes.push(Change::Sent(id));
    }
}
