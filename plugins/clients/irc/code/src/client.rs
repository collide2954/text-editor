//! All networks of the user, with their connections.

use std::collections::{BTreeMap, VecDeque};

use text_editor_interface::{ConnectionId, Secret};

use crate::backoff::Backoff;
use crate::chat::{Chat, ChatId, ChatKind, NetworkId};
use crate::history::MessageId;
use crate::interface::{Change, Closed, Input, Output, Problem, SendId, State};
use crate::line::{Line, decoded};
use crate::network::{Completion, Network, Phase, Said, Unsaved, Upstream};
use crate::settings::{Fingerprint, Settings};
use crate::text::plain_name;

/// The time in which a connection must open, in milliseconds.
const CONNECT: i64 = 30_000;
/// The time after which a connection is not a failed attempt.
const STABLE: i64 = 60_000;
/// The delay before new read positions are saved, so that not each message causes it.
const SAVE_DELAY: i64 = 10_000;
/// The number of networks of one bouncer. Each of them needs a connection.
const MOST_CHILDREN: usize = 50;
/// The length of a line. The standard allows 8191 bytes of tags, and some servers send long texts.
const LONGEST_LINE: usize = 32 * 1024;

#[derive(Debug)]
enum Link {
    Stopped,
    /// Waits for the password from the keyring.
    Password,
    Connecting {
        until: i64,
    },
    Open {
        since: i64,
    },
    Waiting {
        reason: String,
        until: i64,
    },
    Failed(String),
    Untrusted {
        fingerprint: Fingerprint,
        reason: String,
    },
}

#[derive(Debug)]
struct Entry {
    network: Network,
    /// The bouncer that has told the client about this network.
    parent: Option<NetworkId>,
    link: Link,
    connection: Option<ConnectionId>,
    password: Option<Secret>,
    /// The start of a line.
    received: Vec<u8>,
    backoff: Backoff,
}

impl Entry {
    fn new(network: Network, parent: Option<NetworkId>) -> Self {
        Self {
            network,
            parent,
            link: Link::Stopped,
            connection: None,
            password: None,
            received: Vec::new(),
            backoff: Backoff::new(),
        }
    }

    fn state(&self) -> State {
        match &self.link {
            Link::Stopped => State::Stopped,
            Link::Password | Link::Connecting { .. } => State::Connecting,
            Link::Open { .. } => match &self.network.upstream {
                _ if self.network.phase != Phase::Online => State::Connecting,
                Some(upstream) if !upstream.is_online => State::Unreachable(upstream.error.clone()),
                _ => State::Online,
            },
            Link::Waiting { reason, until } => {
                State::Waiting { reason: reason.clone(), until: *until }
            }
            Link::Failed(reason) => State::Failed(reason.clone()),
            Link::Untrusted { fingerprint, reason } => {
                State::Untrusted { fingerprint: *fingerprint, reason: reason.clone() }
            }
        }
    }
}

/// A network with its chats, for the display.
#[derive(Clone, Copy, Debug)]
pub struct NetworkView<'a> {
    entry: &'a Entry,
}

impl<'a> NetworkView<'a> {
    pub const fn id(self) -> NetworkId {
        self.entry.network.id
    }

    pub fn name(self) -> &'a str {
        &self.entry.network.settings.name
    }

    /// Returns the bouncer that this network belongs to, if the bouncer has told the client about
    /// it.
    pub const fn parent(self) -> Option<NetworkId> {
        self.entry.parent
    }

    pub fn state(self) -> State {
        self.entry.state()
    }

    pub fn nick(self) -> &'a str {
        &self.entry.network.nick
    }

    pub const fn is_away(self) -> bool {
        self.entry.network.is_away
    }

    pub const fn settings(self) -> &'a Settings {
        &self.entry.network.settings
    }

    /// Returns the messages of the server, then the channels, and then the people.
    pub fn chats(self) -> Vec<&'a Chat> {
        let mut chats: Vec<_> = self.entry.network.chats.values().collect();
        chats.sort_by_cached_key(|chat| (chat.kind, chat.name.to_lowercase()));
        chats
    }
}

/// The read positions of the chats by the names of the networks and the chats, in milliseconds.
/// They are for servers that do not store them.
pub type Positions = BTreeMap<String, BTreeMap<String, i64>>;

/// The networks of the user. It receives an [`Input`] from the host or a request of the user, and
/// then [`Client::output`] returns what the host has to do. All times are in milliseconds since
/// 1970.
#[derive(Debug)]
pub struct Client {
    entries: BTreeMap<NetworkId, Entry>,
    next_network: u32,
    next_connection: u32,
    next_send: u64,
    is_watched: bool,
    positions: Positions,
    /// The time at which new read positions are saved.
    save_at: Option<i64>,
    outputs: VecDeque<Output>,
}

impl Client {
    /// Creates a client that is not connected to a network yet.
    pub fn new(settings: Vec<Settings>, positions: Positions) -> Self {
        let mut client = Self {
            entries: BTreeMap::new(),
            next_network: 1,
            next_connection: 1,
            next_send: 1,
            is_watched: false,
            positions,
            save_at: None,
            outputs: VecDeque::new(),
        };
        for settings in settings {
            client.insert(settings, None);
        }
        client
    }

    fn insert(&mut self, settings: Settings, parent: Option<NetworkId>) -> NetworkId {
        let id = NetworkId(self.next_network);
        self.next_network += 1;
        let mut network = Network::new(id, settings, self.is_watched);
        network.positions = self.positions.get(&network.settings.name).cloned().unwrap_or_default();
        self.entries.insert(id, Entry::new(network, parent));
        self.outputs.push_back(Output::Changed(Change::List));
        id
    }

    /// Returns the next thing that the host has to do.
    pub fn output(&mut self) -> Option<Output> {
        self.outputs.pop_front()
    }

    /// Returns the networks in the order of their names. The networks of a bouncer follow it.
    pub fn networks(&self) -> Vec<NetworkView<'_>> {
        let name = |id: NetworkId| {
            self.entries.get(&id).map(|entry| entry.network.settings.name.to_lowercase())
        };
        let mut entries: Vec<_> = self.entries.values().collect();
        entries.sort_by_cached_key(|entry| {
            let id = entry.network.id;
            let root = entry.parent.unwrap_or(id);
            (name(root), root, entry.parent.is_some(), name(id), id)
        });
        entries.into_iter().map(|entry| NetworkView { entry }).collect()
    }

    pub fn network(&self, id: NetworkId) -> Option<NetworkView<'_>> {
        self.entries.get(&id).map(|entry| NetworkView { entry })
    }

    pub fn chat(&self, id: ChatId) -> Option<&Chat> {
        self.entries.get(&id.network)?.network.chat(id.number)
    }

    /// Returns the number of chats that need the attention of the user.
    pub fn news(&self) -> usize {
        let chats = self.entries.values().flat_map(|entry| entry.network.chats.values());
        chats.filter(|chat| chat.has_news()).count()
    }

    /// Returns the settings of all networks, without those that a bouncer has told.
    pub fn settings(&self) -> Vec<&Settings> {
        let own = self.entries.values().filter(|entry| entry.parent.is_none());
        own.map(|entry| &entry.network.settings).collect()
    }

    pub const fn positions(&self) -> &Positions {
        &self.positions
    }

    /// Returns the time at which the client needs an [`Input::Tick`].
    pub fn next_tick(&self, now: i64) -> Option<i64> {
        let of_entry = |entry: &Entry| match entry.link {
            Link::Connecting { until } | Link::Waiting { until, .. } => Some(until),
            _ => entry.network.next_tick(now),
        };
        self.entries.values().filter_map(of_entry).chain(self.save_at).min()
    }

    // The requests of the user.

    /// Connects to all networks that are not connected.
    pub fn connect_all(&mut self, now: i64) {
        for id in self.entries.keys().copied().collect::<Vec<_>>() {
            self.connect(id, now);
        }
    }

    /// Connects to a network, or does nothing if it is connected.
    pub fn connect(&mut self, id: NetworkId, now: i64) {
        let Some(entry) = self.entries.get_mut(&id) else { return };
        if matches!(entry.link, Link::Password | Link::Connecting { .. } | Link::Open { .. }) {
            return;
        }
        let settings = &entry.network.settings;
        if settings.has_password && entry.password.is_none() {
            self.outputs.push_back(Output::LoadPassword(settings.account()));
            entry.link = Link::Password;
        } else {
            self.open(id, now);
        }
        self.outputs.push_back(Output::Changed(Change::List));
    }

    fn open(&mut self, id: NetworkId, now: i64) {
        let Some(entry) = self.entries.get_mut(&id) else { return };
        let connection = ConnectionId(self.next_connection);
        self.next_connection = self.next_connection.wrapping_add(1);
        entry.connection = Some(connection);
        entry.received.clear();
        entry.link = Link::Connecting { until: now + CONNECT };
        let settings = &entry.network.settings;
        self.outputs.push_back(Output::Connect {
            connection,
            host: settings.host.clone(),
            port: settings.port(),
            tls: settings.tls,
            certificate: settings.certificate,
        });
    }

    /// Closes the connection to a network until [`Client::connect`]. For a network of a bouncer,
    /// this closes all connections to the bouncer.
    pub fn disconnect(&mut self, id: NetworkId) {
        let root = self.root(id);
        self.stop_children(root);
        self.close(root, Link::Stopped);
    }

    fn root(&self, id: NetworkId) -> NetworkId {
        self.entries.get(&id).and_then(|entry| entry.parent).unwrap_or(id)
    }

    fn stop_children(&mut self, id: NetworkId) {
        for child in self.children(id) {
            self.close(child, Link::Stopped);
        }
    }

    fn children(&self, id: NetworkId) -> Vec<NetworkId> {
        let children = self.entries.values().filter(|entry| entry.parent == Some(id));
        children.map(|entry| entry.network.id).collect()
    }

    /// Closes a connection from this side.
    fn close(&mut self, id: NetworkId, link: Link) {
        let Some(entry) = self.entries.get_mut(&id) else { return };
        if let Some(connection) = entry.connection.take() {
            if entry.network.phase == Phase::Online {
                let quit = format!("{}\r\n", Line::new("QUIT", []));
                self.outputs.push_back(Output::Send(connection, quit.into_bytes()));
            }
            self.outputs.push_back(Output::Close(connection));
        }
        entry.link = link;
        entry.network.lose();
        self.collect(id);
    }

    /// Closes all connections, before the program ends.
    pub fn stop(&mut self) {
        for id in self.entries.keys().copied().collect::<Vec<_>>() {
            self.close(id, Link::Stopped);
        }
        self.save_positions();
    }

    /// Adds a network and connects to it.
    pub fn add(&mut self, settings: Settings, password: Option<Secret>, now: i64) -> NetworkId {
        let id = self.insert(settings, None);
        self.store_password(id, password);
        self.outputs.push_back(Output::SaveSettings);
        self.connect(id, now);
        id
    }

    /// Changes the settings of a network and connects to it again. Without a new password, the old
    /// one stays if the server and the login are the same.
    pub fn edit(&mut self, id: NetworkId, settings: Settings, password: Option<Secret>, now: i64) {
        let Some(entry) = self.entries.get(&id) else { return };
        let old = entry.network.settings.clone();
        self.disconnect(id);
        let Some(entry) = self.entries.get_mut(&id) else { return };
        if settings.account() != old.account() || !settings.has_password {
            entry.password = None;
        }
        if let Some(positions) = self.positions.remove(&old.name) {
            self.positions.insert(settings.name.clone(), positions);
        }
        entry.network.settings = settings;
        entry.backoff = Backoff::new();
        self.store_password(id, password);
        self.renew_children(id);
        self.delete_password(&old);
        self.outputs.push_back(Output::SaveSettings);
        self.connect(id, now);
    }

    /// Copies the new settings of a bouncer to its networks.
    fn renew_children(&mut self, id: NetworkId) {
        let Some(root) = self.entries.get(&id) else { return };
        let (settings, password) = (root.network.settings.clone(), root.password.clone());
        for child in self.children(id) {
            if let Some(Entry { network, password: own, backoff, .. }) =
                self.entries.get_mut(&child)
            {
                let name = std::mem::take(&mut network.settings.name);
                network.settings = Settings { name, channels: Vec::new(), ..settings.clone() };
                own.clone_from(&password);
                *backoff = Backoff::new();
            }
        }
    }

    /// Deletes a network with its password and its messages.
    pub fn remove(&mut self, id: NetworkId) {
        let id = self.root(id);
        self.disconnect(id);
        for child in self.children(id) {
            self.forget(child);
        }
        if let Some(entry) = self.forget(id) {
            self.positions.remove(&entry.network.settings.name);
            self.delete_password(&entry.network.settings);
            self.outputs.extend([Output::SaveSettings, Output::SavePositions]);
        }
    }

    fn store_password(&mut self, id: NetworkId, password: Option<Secret>) {
        let Some(entry) = self.entries.get_mut(&id) else { return };
        if let Some(password) = password {
            entry.password = Some(password.clone());
            entry.network.settings.has_password = true;
            let account = entry.network.settings.account();
            self.outputs.push_back(Output::SavePassword(account, password));
        }
    }

    /// Deletes an entry of the keyring that no network uses anymore.
    fn delete_password(&mut self, old: &Settings) {
        let account = old.account();
        let is_used =
            self.settings().iter().any(|own| own.has_password && own.account() == account);
        if old.has_password && !is_used {
            self.outputs.push_back(Output::DeletePassword(account));
        }
    }

    /// Accepts the certificate that is the reason of [`State::Untrusted`], and connects again. All
    /// networks of a bouncer have its certificate.
    pub fn trust(&mut self, id: NetworkId, now: i64) {
        let Some(Entry { link: Link::Untrusted { fingerprint, .. }, .. }) = self.entries.get(&id)
        else {
            return;
        };
        let (fingerprint, root) = (*fingerprint, self.root(id));
        for id in std::iter::once(root).chain(self.children(root)) {
            let Some(entry) = self.entries.get_mut(&id) else { continue };
            entry.network.settings.certificate = Some(fingerprint);
            if matches!(entry.link, Link::Untrusted { .. }) {
                self.connect(id, now);
            }
        }
        self.outputs.push_back(Output::SaveSettings);
    }

    /// Sends a message, or runs a command such as `/join #rust`. For a message, it returns the
    /// number of the [`Change::Sent`] or the [`Change::NotSent`] that follows.
    pub fn say(&mut self, chat: ChatId, text: &str, now: i64) -> Result<Option<SendId>, Problem> {
        let id = SendId(self.next_send);
        self.next_send += 1;
        let said = self.entry(chat)?.network.say(chat.number, text, id, now)?;
        match said {
            Said::Connect => self.connect(self.root(chat.network), now),
            Said::Disconnect => self.disconnect(chat.network),
            Said::Message | Said::Done => self.pump(chat.network, now),
        }
        Ok((said == Said::Message).then_some(id))
    }

    fn entry(&mut self, chat: ChatId) -> Result<&mut Entry, Problem> {
        let entry = self.entries.get_mut(&chat.network).ok_or(Problem::NoChat)?;
        if entry.network.chat(chat.number).is_some() { Ok(entry) } else { Err(Problem::NoChat) }
    }

    /// Joins a channel, or opens a conversation with a person. [`Change::Opened`] follows.
    pub fn open_chat(&mut self, id: NetworkId, name: &str, now: i64) -> Result<(), Problem> {
        let chat = ChatId { network: id, number: 0 };
        let command =
            if self.entry(chat)?.network.server.is_channel(name) { "join" } else { "query" };
        self.say(chat, &format!("/{command} {name}"), now).map(drop)
    }

    /// Leaves a channel, or removes it from the list if the user is not in it. A conversation with a
    /// person is removed.
    pub fn leave(&mut self, chat: ChatId, now: i64) -> Result<(), Problem> {
        let network = &mut self.entry(chat)?.network;
        let Some(own) = network.chat(chat.number) else { return Err(Problem::NoChat) };
        match own.kind {
            ChatKind::Server => return Err(Problem::NoChannel),
            ChatKind::Channel if own.is_joined => {
                let name = own.name.clone();
                network.ask_to_leave(&name);
            }
            ChatKind::Channel | ChatKind::Person => network.remove(chat.number),
        }
        self.pump(chat.network, now);
        Ok(())
    }

    /// Marks the messages of a chat up to this one as read.
    pub fn see(&mut self, chat: ChatId, up_to: MessageId, now: i64) {
        if let Ok(entry) = self.entry(chat) {
            entry.network.see(chat.number, up_to);
            self.pump(chat.network, now);
        }
    }

    /// Requests older messages. Returns whether a [`Change::History`] follows.
    pub fn load_older(&mut self, chat: ChatId, now: i64) -> bool {
        let Ok(entry) = self.entry(chat) else { return false };
        let is_coming = entry.network.load_older(chat.number);
        self.pump(chat.network, now);
        is_coming
    }

    /// Reduces the memory for a chat that no window shows.
    pub fn close_chat(&mut self, chat: ChatId) {
        if let Some(entry) = self.entries.get_mut(&chat.network)
            && let Some(chat) = entry.network.chats.get_mut(&chat.number)
        {
            chat.history.shrink();
        }
    }

    /// Completes the last word of an input up to the cursor.
    pub fn complete(&self, chat: ChatId, text: &str) -> Completion {
        let entry = self.entries.get(&chat.network);
        entry.map_or_default(|entry| entry.network.complete(chat.number, text))
    }

    // The reports of the host.

    pub fn handle(&mut self, input: Input, now: i64) {
        match input {
            Input::Opened(connection) => {
                if let Some(entry) = self.connected(connection) {
                    entry.link = Link::Open { since: now };
                    entry.network.start(entry.password.clone(), now);
                    let id = entry.network.id;
                    self.pump(id, now);
                }
            }
            Input::Received(connection, bytes) => self.receive(connection, &bytes, now),
            Input::Written(connection) => {
                if let Some(entry) = self.connected(connection) {
                    entry.network.written(now);
                    let id = entry.network.id;
                    self.pump(id, now);
                }
            }
            Input::Closed(connection, reason) => {
                if let Some(entry) = self.connected(connection) {
                    let id = entry.network.id;
                    entry.connection = None;
                    self.lose(id, reason, now);
                }
            }
            Input::Password(account, result) => self.have_password(&account, &result, now),
            Input::Tick => self.tick(now),
            Input::Watched(is_watched) => self.watch(is_watched, now),
        }
    }

    /// Returns the network of a connection, unless the client has closed it.
    fn connected(&mut self, connection: ConnectionId) -> Option<&mut Entry> {
        self.entries.values_mut().find(|entry| entry.connection == Some(connection))
    }

    fn receive(&mut self, connection: ConnectionId, bytes: &[u8], now: i64) {
        let Some(entry) = self.connected(connection) else { return };
        let id = entry.network.id;
        for byte in bytes {
            if *byte != b'\n' {
                // The rest of a line that is too long is not kept.
                if entry.received.len() < LONGEST_LINE {
                    entry.received.push(*byte);
                }
                continue;
            }
            let received = std::mem::take(&mut entry.received);
            let line = received.strip_suffix(b"\r").unwrap_or(&received);
            if let Some(line) = Line::read(&decoded(line)) {
                entry.network.receive(line, now);
            }
        }
        self.pump(id, now);
    }

    fn have_password(&mut self, account: &str, result: &Result<Option<Secret>, String>, now: i64) {
        let waiting = self.entries.values().filter(|entry| {
            matches!(entry.link, Link::Password) && entry.network.settings.account() == account
        });
        for id in waiting.map(|entry| entry.network.id).collect::<Vec<_>>() {
            let Some(entry) = self.entries.get_mut(&id) else { continue };
            match result {
                Ok(Some(password)) => {
                    entry.password = Some(password.clone());
                    self.open(id, now);
                }
                Ok(None) => {
                    let text = "The password of this network is not in the keyring. Edit the network to \
                                enter it";
                    entry.link = Link::Failed(text.into());
                }
                Err(reason) => entry.link = Link::Failed(reason.clone()),
            }
        }
        self.outputs.push_back(Output::Changed(Change::List));
    }

    fn tick(&mut self, now: i64) {
        for id in self.entries.keys().copied().collect::<Vec<_>>() {
            let Some(entry) = self.entries.get_mut(&id) else { continue };
            match entry.link {
                Link::Waiting { until, .. } if now >= until => self.connect(id, now),
                Link::Connecting { until } if now >= until => {
                    self.outputs.extend(entry.connection.take().map(Output::Close));
                    self.lose(id, Closed::Failed("The server does not answer".into()), now);
                }
                Link::Open { .. } => {
                    entry.network.tick(now);
                    self.pump(id, now);
                }
                _ => {}
            }
        }
        if self.save_at.is_some_and(|at| now >= at) {
            self.save_positions();
        }
    }

    fn watch(&mut self, is_watched: bool, now: i64) {
        self.is_watched = is_watched;
        for id in self.entries.keys().copied().collect::<Vec<_>>() {
            let Some(entry) = self.entries.get_mut(&id) else { continue };
            entry.network.watch(is_watched);
            // The user does not want to wait for the next attempt.
            if is_watched && matches!(entry.link, Link::Waiting { .. }) {
                self.connect(id, now);
            }
            self.pump(id, now);
        }
        if !is_watched {
            self.save_positions();
        }
    }

    /// Records that a connection is closed, and plans the next one.
    fn lose(&mut self, id: NetworkId, closed: Closed, now: i64) {
        let Some(entry) = self.entries.get_mut(&id) else { return };
        let end = entry.network.end.take();
        if let Link::Open { since } = entry.link
            && now >= since + STABLE
        {
            entry.backoff = Backoff::new();
        }
        entry.link = match (end, closed) {
            (Some(end), _) if end.is_final => Link::Failed(end.reason),
            (None, Closed::Certificate { fingerprint, reason }) => {
                Link::Untrusted { fingerprint, reason }
            }
            (end, Closed::Failed(reason) | Closed::Certificate { reason, .. }) => {
                let reason = end.map_or(reason, |end| end.reason);
                Link::Waiting { reason, until: now + entry.backoff.after_failure() }
            }
        };
        if let Link::Waiting { reason, .. }
        | Link::Failed(reason)
        | Link::Untrusted { reason, .. } = &entry.link
        {
            let reason = reason.clone();
            entry.network.note(now, &reason);
        }
        // The keyring can have another password by the next attempt.
        if matches!(entry.link, Link::Failed(_)) {
            entry.password = None;
            self.stop_children(id);
        }
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.network.lose();
        }
        self.collect(id);
    }

    /// Moves the lines and the changes of a network to the outputs.
    fn pump(&mut self, id: NetworkId, now: i64) {
        let Some(entry) = self.entries.get_mut(&id) else { return };
        if let Some(connection) = entry.connection {
            while entry.network.end.is_none()
                && let Some(line) = entry.network.pop(now)
            {
                self.outputs
                    .push_back(Output::Send(connection, format!("{line}\r\n").into_bytes()));
            }
            if entry.network.end.is_some() {
                entry.connection = None;
                self.outputs.push_back(Output::Close(connection));
                self.lose(id, Closed::Failed(String::new()), now);
                return;
            }
        }
        for (upstream, attributes) in std::mem::take(&mut entry.network.found) {
            self.find_network(id, upstream, attributes, now);
        }
        self.collect(id);
        if self.save_at.is_none()
            && let Some(entry) = self.entries.get_mut(&id)
            && entry.network.unsaved.remove(&Unsaved::Positions)
        {
            self.save_at = Some(now + SAVE_DELAY);
        }
    }

    fn collect(&mut self, id: NetworkId) {
        let Some(entry) = self.entries.get_mut(&id) else { return };
        for change in std::mem::take(&mut entry.network.changes) {
            // Many lines change the list, but it is drawn once.
            let output = Output::Changed(change);
            if self.outputs.back() != Some(&output) {
                self.outputs.push_back(output);
            }
        }
        if entry.network.unsaved.remove(&Unsaved::Settings) {
            self.outputs.push_back(Output::SaveSettings);
        }
    }

    /// Adds, changes or removes a network of a bouncer.
    fn find_network(
        &mut self,
        parent: NetworkId,
        upstream: String,
        attributes: Option<String>,
        now: i64,
    ) {
        let is_same = |entry: &&Entry| {
            let own = entry.network.upstream.as_ref().map(|own| &own.id);
            entry.parent == Some(parent) && own == Some(&upstream)
        };
        let known = self.entries.values().find(is_same).map(|entry| entry.network.id);
        let Some(attributes) = attributes else {
            if let Some(id) = known {
                self.close(id, Link::Stopped);
                self.forget(id);
            }
            return;
        };
        let Some(id) = known.or_else(|| self.insert_child(parent, upstream)) else { return };
        if let Some(Entry { network, .. }) = self.entries.get_mut(&id)
            && let Some(own) = &mut network.upstream
        {
            own.update(&attributes);
            network.settings.name = plain_name(&own.name);
        }
        self.connect(id, now);
        self.outputs.push_back(Output::Changed(Change::List));
    }

    /// Adds a network that the bouncer has told. It has the login of the bouncer.
    fn insert_child(&mut self, parent: NetworkId, upstream: String) -> Option<NetworkId> {
        if self.children(parent).len() >= MOST_CHILDREN {
            return None;
        }
        let root = self.entries.get(&parent)?;
        let password = root.password.clone();
        let settings = Settings { channels: Vec::new(), ..root.network.settings.clone() };
        let id = self.insert(settings, Some(parent));
        let entry = self.entries.get_mut(&id)?;
        entry.password = password;
        entry.network.upstream = Some(Upstream { id: upstream, ..Upstream::default() });
        Some(id)
    }

    /// Removes a network with its chats.
    fn forget(&mut self, id: NetworkId) -> Option<Entry> {
        let entry = self.entries.remove(&id)?;
        let gone = entry.network.chats.values().map(|chat| Output::Changed(Change::Gone(chat.id)));
        self.outputs.extend(gone);
        self.outputs.push_back(Output::Changed(Change::List));
        Some(entry)
    }

    /// Requests that the host saves the read positions of the servers that do not store them.
    fn save_positions(&mut self) {
        self.save_at = None;
        let mut has_changed = false;
        for entry in self.entries.values_mut() {
            entry.network.unsaved.remove(&Unsaved::Positions);
            let new = entry.network.new_positions();
            if new.is_empty() {
                continue;
            }
            let own = self.positions.entry(entry.network.settings.name.clone()).or_default();
            for (name, position) in new {
                has_changed |= own.insert(name, position) != Some(position);
            }
        }
        if has_changed {
            self.outputs.push_back(Output::SavePositions);
        }
    }
}
