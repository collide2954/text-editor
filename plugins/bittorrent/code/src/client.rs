//! The client: all torrents of the user, and what they do with the messages from outside.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::time::Duration;

use bytes::{Bytes, BytesMut};

use crate::address::Filter;
use crate::hash::InfoHash;
use crate::magnet::Magnet;
use crate::metainfo::{Info, Metainfo};
use crate::peer::Source;
use crate::picker::Key;
use crate::saved::{Saved, read_list, write_list};
use crate::shared::{Action, Job, Link, Opened, Report, Settings, Shared};
use crate::table::Table;
use crate::torrent::{Options, Torrent};
use crate::tracker::{Answer, Exchange, Received};
use crate::wire::{Broken, HANDSHAKE, Handshake};

/// The time between two looks at the clock.
const TICK: Duration = Duration::from_secs(1);
/// The time that a peer has for its first message.
const GREET: Duration = Duration::from_secs(20);
/// The number of connections beyond the limit that a peer can open to name its torrent.
const MOST_GUESTS: usize = 20;
/// The time between two versions of the saved nodes of the hash table.
const SAVE_NODES: Duration = Duration::from_mins(10);
/// The number of torrents.
const MOST_TORRENTS: usize = 500;

/// The name of the saved value with the nodes of the hash table.
const NODES: &str = "nodes";

/// A peer that has opened a connection, but has not named a torrent.
#[derive(Debug)]
struct Guest {
    address: SocketAddr,
    since: Duration,
    buffer: BytesMut,
}

/// The client for torrents. It works without sockets, files and a clock. [`Client::next_action`] returns
/// the next task for them, and the other functions get the results.
#[derive(Debug)]
pub struct Client {
    torrents: BTreeMap<InfoHash, Torrent>,
    /// The torrents in the order in which the user has added them.
    order: Vec<InfoHash>,
    shared: Shared,
    guests: BTreeMap<Key, Guest>,
    /// The announcements over UDP that wait for a message of the tracker.
    exchanges: BTreeMap<u64, Exchange>,
    table: Option<Table>,
    saved_nodes: Vec<u8>,
    nodes_saved: Duration,
    ticked: Option<Duration>,
}

/// A torrent that the user adds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Addition {
    Magnet(Magnet),
    File(Box<Metainfo>),
}

impl Addition {
    pub fn hash(&self) -> InfoHash {
        match self {
            Self::Magnet(magnet) => magnet.hash,
            Self::File(file) => file.info.hash,
        }
    }
}

impl Client {
    /// The name of the saved value with the list of the torrents.
    pub const LIST: &'static str = "torrents";

    pub fn new(settings: Settings, filter: Filter, port: u16, random: fastrand::Rng) -> Self {
        Self {
            torrents: BTreeMap::new(),
            order: Vec::new(),
            shared: Shared::new(settings, filter, port, random),
            guests: BTreeMap::new(),
            exchanges: BTreeMap::new(),
            table: None,
            saved_nodes: Vec::new(),
            nodes_saved: Duration::ZERO,
            ticked: None,
        }
    }

    /// Continues the torrents of the last start. `load` returns the values that the client has saved.
    pub fn restore(&mut self, mut load: impl FnMut(&str) -> Option<Vec<u8>>, now: Duration) {
        self.shared.now = now;
        self.saved_nodes = load(NODES).unwrap_or_default();
        for hash in read_list(&load(Self::LIST).unwrap_or_default()) {
            let saved = load(&hash.to_string()).and_then(|saved| Saved::read(&saved));
            let Some(saved) = saved.filter(|saved| saved.hash == hash) else { continue };
            let info = load(&format!("{hash}.torrent")).and_then(|info| Info::restore(&info).ok());
            let is_paused = saved.is_paused;
            let mut torrent = Torrent::restore(saved, info, &mut self.shared);
            if !is_paused {
                torrent.start(false, &mut self.shared);
            }
            if self.torrents.insert(hash, torrent).is_none() {
                self.order.push(hash);
            }
        }
        self.work(now);
    }

    /// Returns the names of the values that [`Client::restore`] needs besides the list.
    pub fn saved_names(list: &[u8]) -> Vec<String> {
        let hashes = read_list(list);
        let names = hashes.iter().flat_map(|hash| [hash.to_string(), format!("{hash}.torrent")]);
        names.chain([NODES.to_owned()]).collect()
    }

    /// Adds a torrent of the user.
    pub fn add(
        &mut self,
        addition: Addition,
        options: Options,
        now: Duration,
    ) -> Result<InfoHash, String> {
        self.shared.now = now;
        let hash = addition.hash();
        if self.torrents.contains_key(&hash) {
            return Err("The torrent is already in the list".into());
        }
        if self.torrents.len() >= MOST_TORRENTS {
            return Err("There are too many torrents".into());
        }
        let is_paused = options.is_paused;
        let shared = &mut self.shared;
        let mut torrent = match addition {
            Addition::Magnet(Magnet { hash, name, trackers, peers }) => {
                let mut torrent = Torrent::new(hash, None, name, trackers, options, shared);
                for peer in peers {
                    torrent.contacts.add(peer, Source::User, shared.filter);
                }
                torrent
            }
            Addition::File(file) => {
                let Metainfo { info, trackers, nodes } = *file;
                let is_private = info.is_private;
                let torrent = Torrent::new(hash, Some(info), None, trackers, options, shared);
                for (host, port) in nodes.into_iter().filter(|_| !is_private) {
                    let job = shared.number();
                    shared.jobs.insert(job, Job::Node);
                    shared.act(Action::Resolve { job, host, port });
                }
                torrent
            }
        };
        torrent.save_info(shared);
        if is_paused {
            torrent.save(shared);
        } else {
            torrent.start(false, shared);
        }
        self.torrents.insert(hash, torrent);
        self.order.push(hash);
        self.save_list();
        self.work(now);
        Ok(hash)
    }

    fn save_list(&mut self) {
        let value = write_list(self.order.iter().copied()).into();
        self.shared.act(Action::Save { name: Self::LIST.into(), value, after: None });
    }

    fn with(&mut self, hash: InfoHash, now: Duration, act: impl FnOnce(&mut Torrent, &mut Shared)) {
        self.shared.now = now;
        if let Some(torrent) = self.torrents.get_mut(&hash) {
            act(torrent, &mut self.shared);
        }
        self.work(now);
    }

    pub fn pause(&mut self, hash: InfoHash, now: Duration) {
        self.with(hash, now, Torrent::pause);
    }

    /// Continues a torrent, also one that has reached the ratio.
    pub fn resume(&mut self, hash: InfoHash, now: Duration) {
        self.with(hash, now, |torrent, shared| torrent.start(torrent.is_complete(), shared));
    }

    /// Removes a torrent from the list, and its files if `deletes`.
    pub fn remove(&mut self, hash: InfoHash, deletes: bool, now: Duration) {
        self.with(hash, now, |torrent, shared| {
            torrent.pause(shared);
            if deletes && let Some(place) = torrent.place_on_disk() {
                shared.act(Action::Delete { hash, place });
            }
            shared.act(Action::Erase { name: hash.to_string() });
            shared.act(Action::Erase { name: format!("{hash}.torrent") });
        });
        if self.torrents.remove(&hash).is_some() {
            self.order.retain(|other| *other != hash);
            self.save_list();
        }
    }

    /// Selects all files of a torrent without the `skipped` ones.
    pub fn select(&mut self, hash: InfoHash, skipped: BTreeSet<usize>, now: Duration) {
        self.with(hash, now, |torrent, shared| torrent.select(skipped, shared));
    }

    /// Compares the files on the disk with the torrent.
    pub fn check(&mut self, hash: InfoHash, now: Duration) {
        self.with(hash, now, Torrent::recheck);
    }

    /// Requests more peers from the trackers and the hash table now.
    pub fn hurry(&mut self, hash: InfoHash, now: Duration) {
        self.with(hash, now, Torrent::hurry);
    }

    pub fn set(&mut self, settings: Settings, now: Duration) {
        self.shared.now = now;
        if !settings.has_table {
            self.table = None;
        }
        self.shared.set(settings);
        self.work(now);
    }

    /// Returns the addresses that the client can use.
    pub const fn filter(&self) -> Filter {
        self.shared.filter
    }

    pub const fn settings(&self) -> &Settings {
        &self.shared.settings
    }

    /// Ends all connections, and tells the trackers. The next start continues the torrents.
    pub fn end(&mut self, now: Duration) {
        self.shared.now = now;
        for torrent in self.torrents.values_mut() {
            torrent.end(&mut self.shared);
        }
        for key in self.guests.keys().copied().collect::<Vec<_>>() {
            self.refuse(key);
        }
        self.save_nodes();
        self.table = None;
    }

    pub fn torrents(&self) -> impl Iterator<Item = &Torrent> {
        self.order.iter().filter_map(|hash| self.torrents.get(hash))
    }

    pub fn torrent(&self, hash: InfoHash) -> Option<&Torrent> {
        self.torrents.get(&hash)
    }

    /// Returns the number of nodes in the hash table of the client.
    pub fn nodes(&self) -> usize {
        self.table.as_ref().map_or(0, Table::nodes)
    }

    /// Returns the size of the pieces in memory that are not on the disk, and of the parts of files for
    /// others.
    pub fn memory(&self) -> u64 {
        self.shared.budget.used() + self.shared.cache.size()
    }

    /// Returns the next thing that the client needs.
    pub fn next_action(&mut self) -> Option<Action> {
        self.shared.actions.pop_front()
    }

    /// Returns the time when the client needs [`Client::work`] again, or `None` if it does nothing.
    pub fn timeout(&self) -> Option<Duration> {
        let is_busy = self.torrents.values().any(Torrent::is_running)
            || !self.guests.is_empty()
            || !self.exchanges.is_empty();
        if !is_busy {
            return None;
        }
        let (now, shared) = (self.shared.now, &self.shared);
        let tick = self.ticked.map_or(now, |ticked| ticked + TICK);
        let times = [
            Some(tick),
            shared.down.wait(now).filter(|_| shared.waits_down),
            shared.up.wait(now).filter(|_| shared.waits_up),
            self.table.as_ref().and_then(Table::timeout),
        ];
        let deadlines = self.exchanges.values().map(|exchange| exchange.deadline);
        times.into_iter().flatten().chain(deadlines).min()
    }

    /// Notes the time, and does what it requires.
    pub fn work(&mut self, now: Duration) {
        self.shared.now = now;
        if self.ticked.is_none_or(|ticked| now >= ticked + TICK) {
            self.ticked = Some(now);
            self.tick();
        }
        if self.shared.waits_down && self.shared.down.is_open(now) {
            self.shared.waits_down = false;
            self.torrents.values_mut().for_each(|torrent| torrent.fill_all(&mut self.shared));
        }
        if self.shared.waits_up && self.shared.up.is_open(now) {
            self.shared.waits_up = false;
            self.torrents.values_mut().for_each(|torrent| torrent.serve_all(&mut self.shared));
        }
        let late = self.exchanges.iter().filter(|(_, exchange)| exchange.deadline <= now);
        for job in late.map(|(job, _)| *job).collect::<Vec<_>>() {
            self.exchange(job);
        }
        self.use_table();
    }

    fn tick(&mut self) {
        let now = self.shared.now;
        let late = self.guests.iter().filter(|(_, guest)| now >= guest.since + GREET);
        for key in late.map(|(key, _)| *key).collect::<Vec<_>>() {
            self.refuse(key);
        }
        self.torrents.values_mut().for_each(|torrent| torrent.tick(&mut self.shared));
        let is_running = self.torrents.values().any(Torrent::is_running);
        if self.table.is_some() && (!is_running || now >= self.nodes_saved + SAVE_NODES) {
            self.save_nodes();
        }
        if !is_running {
            self.table = None;
        }
    }

    fn save_nodes(&mut self) {
        if let Some(table) = &self.table {
            (self.saved_nodes, self.nodes_saved) = (table.save(), self.shared.now);
            let value = self.saved_nodes.clone().into();
            self.shared.act(Action::Save { name: NODES.into(), value, after: None });
        }
    }

    /// Lets the hash table do its part. It starts with the first torrent that needs it.
    fn use_table(&mut self) {
        let shared = &mut self.shared;
        let now = shared.now;
        if self.table.is_none() && !shared.lookups.is_empty() && shared.settings.has_table {
            let (filter, random) = (shared.filter, &mut shared.random);
            self.table = Some(Table::new(shared.port, filter, &self.saved_nodes, random, now));
            self.nodes_saved = now;
            for (host, port) in shared.settings.routers.clone() {
                let job = shared.number();
                shared.jobs.insert(job, Job::Node);
                shared.act(Action::Resolve { job, host, port });
            }
        }
        let nodes = std::mem::take(&mut shared.nodes);
        let Some(table) = &mut self.table else { return };
        for node in nodes {
            table.add(node, now);
        }
        // The answers of the first nodes are not here yet at the start. Without a node, a lookup ends
        // at once.
        let is_ready = table.nodes() > 0;
        for hash in is_ready.then(|| std::mem::take(&mut shared.lookups)).into_iter().flatten() {
            if let Some(torrent) = self.torrents.get(&hash).filter(|torrent| torrent.is_running()) {
                table.look_up(hash, true, torrent.is_complete(), now);
            }
        }
        table.poll(now);
        while let Some((hash, peers)) = table.found(now) {
            if let Some(torrent) = self.torrents.get_mut(&hash) {
                torrent.add_peers(&peers, Source::Table, shared);
            }
        }
        while let Some((to, bytes)) = table.send() {
            shared.act(Action::Datagram { to, bytes: bytes.into() });
        }
    }

    /// Returns a number for a connection that a peer has opened, or `None` if there are too many.
    pub fn accept(&mut self, address: SocketAddr, now: Duration) -> Option<Key> {
        self.shared.now = now;
        let most = self.shared.settings.connections + MOST_GUESTS;
        let is_running = self.torrents.values().any(Torrent::is_running);
        let is_allowed = self.shared.filter.accepts(address) && is_running;
        if !is_allowed || self.guests.len() >= MOST_GUESTS || self.shared.links.len() >= most {
            return None;
        }
        let key = self.shared.number();
        self.shared.links.insert(key, Link { hash: None, is_open: true });
        self.guests.insert(key, Guest { address, since: now, buffer: BytesMut::new() });
        Some(key)
    }

    fn refuse(&mut self, key: Key) {
        if self.guests.remove(&key).is_some() {
            self.shared.links.remove(&key);
            self.shared.act(Action::Close { key });
        }
    }

    fn of(&mut self, key: Key) -> Option<(&mut Torrent, &mut Shared)> {
        let hash = self.shared.links.get(&key)?.hash?;
        Some((self.torrents.get_mut(&hash)?, &mut self.shared))
    }

    /// Notes that a connection from [`Action::Connect`] is open.
    pub fn connected(&mut self, key: Key, now: Duration) {
        self.shared.now = now;
        if let Some(link) = self.shared.links.get_mut(&key) {
            link.is_open = true;
        }
        if let Some((torrent, shared)) = self.of(key) {
            torrent.connected(key, shared);
        }
    }

    /// Notes the end of a connection, or that it could not be opened.
    pub fn closed(&mut self, key: Key, now: Duration) {
        self.shared.now = now;
        self.guests.remove(&key);
        if let Some((torrent, shared)) = self.of(key) {
            let was_useful = torrent.peers.get(&key).is_some_and(|peer| peer.received > 0);
            torrent.lose_peer(key, was_useful, shared);
        }
        self.shared.links.remove(&key);
    }

    /// Uses bytes from a peer.
    pub fn received(&mut self, key: Key, bytes: &[u8], now: Duration) {
        self.shared.now = now;
        if let Some(guest) = self.guests.get_mut(&key) {
            guest.buffer.extend_from_slice(bytes);
            let handshake = match Handshake::take(&mut guest.buffer) {
                Ok(None) if guest.buffer.len() < HANDSHAKE => return,
                Ok(handshake) => handshake,
                Err(Broken) => None,
            };
            let hash = handshake.map(|handshake| handshake.hash);
            let torrent = hash.and_then(|hash| self.torrents.get_mut(&hash));
            let (Some(torrent), Some(handshake)) = (torrent, handshake) else {
                return self.refuse(key);
            };
            let Some(guest) = self.guests.remove(&key) else { return };
            self.shared.links.insert(key, Link { hash, is_open: true });
            torrent.accept(key, guest.address, handshake, guest.buffer, &mut self.shared);
        } else if let Some((torrent, shared)) = self.of(key) {
            torrent.receive(key, bytes, shared);
        }
        self.work(now);
    }

    /// Notes that bytes from [`Action::Send`] are on their way.
    pub fn sent(&mut self, key: Key, count: u64, now: Duration) {
        self.shared.now = now;
        if let Some((torrent, shared)) = self.of(key) {
            if let Some(peer) = torrent.peers.get_mut(&key) {
                peer.unsent = peer.unsent.saturating_sub(count);
            }
            torrent.serve(key, shared);
        }
    }

    /// Uses a message over UDP, which is from a tracker or from the hash table.
    pub fn datagram(&mut self, from: SocketAddr, bytes: &[u8], now: Duration) {
        self.shared.now = now;
        let from = SocketAddr::new(from.ip().to_canonical(), from.port());
        let mut answers =
            self.exchanges.iter_mut().map(|(job, one)| (*job, one.receive(from, bytes)));
        let answer = answers.find(|(_, received)| *received != Received::Nothing);
        match answer {
            Some((job, Received::Answer(answer))) => {
                self.exchanges.remove(&job);
                self.answer(job, answer);
            }
            Some((job, _)) => self.exchange(job),
            None => {
                if let Some(table) = &mut self.table {
                    table.receive(from, bytes, now);
                }
            }
        }
        self.work(now);
    }

    /// Sends the next message of an announcement over UDP.
    fn exchange(&mut self, job: u64) {
        let Some(exchange) = self.exchanges.get_mut(&job) else { return };
        if let Some((to, bytes)) = exchange.send(self.shared.now, &mut self.shared.random) {
            self.shared.act(Action::Datagram { to, bytes });
        } else {
            self.exchanges.remove(&job);
            self.answer(job, Err("The tracker does not answer".into()));
        }
    }

    fn answer(&mut self, job: u64, answer: Result<Answer, String>) {
        let Some(Job::Announce { hash, tracker }) = self.shared.jobs.remove(&job) else { return };
        if let Some(torrent) = self.torrents.get_mut(&hash) {
            torrent.answer(tracker, job, answer, &mut self.shared);
        }
    }

    /// Uses the addresses of a name.
    pub fn resolved(&mut self, job: u64, result: Result<Vec<SocketAddr>, String>, now: Duration) {
        self.shared.now = now;
        let filter = self.shared.filter;
        let addresses = result.map(|addresses| {
            let addresses = addresses.into_iter().filter(|address| filter.allows(*address));
            addresses.collect::<Vec<_>>()
        });
        if let Some((url, announcement)) = self.shared.exchanges.remove(&job) {
            match addresses {
                Ok(addresses) if addresses.is_empty() => {
                    self.answer(job, Err("The address of the tracker is not allowed".into()));
                }
                Ok(addresses) => {
                    let exchange = Exchange::new(announcement, &url, addresses);
                    self.exchanges.insert(job, exchange);
                    self.exchange(job);
                }
                Err(message) => self.answer(job, Err(message)),
            }
        } else if let Some(Job::Node) = self.shared.jobs.remove(&job)
            && let Some(table) = &mut self.table
        {
            table.enter(&addresses.unwrap_or_default(), now);
        }
        self.work(now);
    }

    /// Uses the answer of an HTTP tracker.
    pub fn fetched(&mut self, job: u64, result: Result<Bytes, String>, now: Duration) {
        self.shared.now = now;
        self.answer(job, result.and_then(|body| Answer::read(&body)));
        self.work(now);
    }

    pub fn opened(&mut self, hash: InfoHash, result: Result<Opened, String>, now: Duration) {
        self.with(hash, now, |torrent, shared| torrent.opened(result, shared));
    }

    /// Uses a part of a file from [`Action::Read`]. `place` is the piece and the start of the part.
    pub fn read(
        &mut self,
        hash: InfoHash,
        place: (u32, u32),
        result: Result<Bytes, String>,
        now: Duration,
    ) {
        self.with(hash, now, |torrent, shared| torrent.read(place.0, place.1, result, shared));
    }

    pub fn written(
        &mut self,
        hash: InfoHash,
        piece: u32,
        result: Result<(), String>,
        now: Duration,
    ) {
        self.with(hash, now, |torrent, shared| torrent.written(piece, result, shared));
    }

    /// Stops a torrent because of a problem.
    pub fn fail(&mut self, hash: InfoHash, message: String, now: Duration) {
        self.with(hash, now, |torrent, shared| torrent.fail(message, shared));
    }

    /// Notes a problem that does not stop a torrent.
    pub fn complain(&mut self, hash: InfoHash, message: String) {
        self.shared.report(Report::Failed(hash, message));
    }
}
