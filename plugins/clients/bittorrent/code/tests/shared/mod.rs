//! Several clients with a network, disks and a clock that exist only in memory.

#![allow(dead_code, reason = "each test program uses its own part")]
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use bytes::{BufMut as _, Bytes, BytesMut};
use frostwire_dht::bencode::Entry;
use frostwire_dht::net::write_endpoint;
use sha1::{Digest as _, Sha1};
use sha2::{Digest as _, Sha256};
use wasm_plugin_bittorrent::wire::{Block, Handshake, Message, Numbers, PeerId};
use wasm_plugin_bittorrent::{
    Action, Addition, Client, Filter, InfoHash, Key, Metainfo, Opened, Options, Part, Phase,
    Report, Settings,
};

pub const LOCAL: Filter = Filter { is_local_allowed: true };
const LATENCY: Duration = Duration::from_millis(20);
pub const PORT: u16 = 6881;

/// Returns content that looks random, but is always the same.
pub fn content(size: usize, seed: u64) -> Vec<u8> {
    let mut content = vec![0; size];
    fastrand::Rng::with_seed(seed).fill(&mut content);
    content
}

/// A torrent with the content of its files.
#[derive(Clone, Debug)]
pub struct Sample {
    pub name: String,
    pub files: Vec<(String, Vec<u8>)>,
    pub piece_length: usize,
    pub trackers: Vec<Vec<String>>,
    pub is_private: bool,
}

impl Sample {
    pub fn new(sizes: &[usize], piece_length: usize) -> Self {
        let files = sizes.iter().enumerate();
        let files =
            files.map(|(index, size)| (format!("{index}.bin"), content(*size, index as u64)));
        let (name, trackers) = ("sample".into(), Vec::new());
        Self { name, files: files.collect(), piece_length, trackers, is_private: false }
    }

    pub fn tracker(mut self, url: &str) -> Self {
        self.trackers.push(vec![url.to_owned()]);
        self
    }

    pub fn private(mut self) -> Self {
        self.is_private = true;
        self
    }

    fn info(&self) -> Entry {
        let all: Vec<u8> = self.files.iter().flat_map(|(_, content)| content.clone()).collect();
        let hashes = all.chunks(self.piece_length).flat_map(|piece| Sha1::digest(piece).to_vec());
        let files = self.files.iter().map(|(path, content)| {
            let mut file = Entry::dict();
            file.set("length", i64::try_from(content.len()).unwrap());
            file.set("path", Entry::List(path.split('/').map(Entry::from).collect()));
            file
        });
        let mut info = Entry::dict();
        info.set("name", self.name.as_str());
        info.set("piece length", i64::try_from(self.piece_length).unwrap());
        info.set("pieces", hashes.collect::<Vec<u8>>());
        info.set("files", Entry::List(files.collect()));
        if self.is_private {
            info.set("private", 1);
        }
        info
    }

    pub fn raw_info(&self) -> Bytes {
        self.info().encode().into()
    }

    pub fn file(&self) -> Vec<u8> {
        let mut root = Entry::dict();
        root.set("info", self.info());
        let group = |group: &Vec<String>| {
            Entry::List(group.iter().map(|url| Entry::from(url.as_str())).collect())
        };
        root.set("announce-list", Entry::List(self.trackers.iter().map(group).collect()));
        root.encode()
    }

    pub fn addition(&self) -> Addition {
        Addition::File(Box::new(Metainfo::read(&self.file()).unwrap()))
    }

    pub fn hash(&self) -> InfoHash {
        self.addition().hash()
    }

    pub fn magnet(&self) -> Addition {
        use std::fmt::Write as _;
        let mut link = format!("magnet:?xt=urn:btih:{}&dn=sample", self.hash());
        self.trackers.iter().flatten().for_each(|url| write!(link, "&tr={url}").unwrap());
        Addition::Magnet(wasm_plugin_bittorrent::Magnet::read(&link).unwrap())
    }

    /// Returns the content of a piece.
    pub fn piece(&self, piece: u32) -> Vec<u8> {
        let all: Vec<u8> = self.files.iter().flat_map(|(_, content)| content.clone()).collect();
        all.chunks(self.piece_length).nth(piece as usize).unwrap().to_vec()
    }
}

/// Returns the root and the hashes of the pieces of a file in version 2.
fn tree(content: &[u8], piece_length: usize) -> ([u8; 32], Vec<u8>) {
    let pair = |pair: &[[u8; 32]]| -> [u8; 32] { Sha256::digest(pair.concat()).into() };
    let reduce = |mut row: Vec<[u8; 32]>, count: usize| {
        for _ in 0..count.ilog2() {
            row = row.chunks(2).map(pair).collect();
        }
        row
    };
    let mut leaves: Vec<[u8; 32]> =
        content.chunks(16_384).map(|block| Sha256::digest(block).into()).collect();
    if content.len() <= piece_length {
        let count = leaves.len().next_power_of_two();
        leaves.resize(count, [0; 32]);
        return (reduce(leaves, count)[0], Vec::new());
    }
    let pieces = content.len().div_ceil(piece_length);
    let blocks = piece_length / 16_384;
    leaves.resize(pieces.next_power_of_two() * blocks, [0; 32]);
    let row = reduce(leaves, blocks);
    (reduce(row.clone(), row.len())[0], row[..pieces].concat())
}

/// Returns a torrent of version 2 with these files.
pub fn version_2(files: &[(&[&str], &[u8])], piece_length: usize) -> Entry {
    let (mut folder, mut layers) = (Entry::dict(), Entry::dict());
    for (path, content) in files {
        let (root, layer) = tree(content, piece_length);
        let mut file = Entry::dict();
        file.set("length", i64::try_from(content.len()).unwrap());
        file.set("pieces root", root.to_vec());
        if !layer.is_empty() {
            layers.set(root, layer);
        }
        let mut entry = Entry::dict();
        entry.set("", file);
        for name in path.iter().skip(1).rev() {
            let mut parent = Entry::dict();
            parent.set(name, entry);
            entry = parent;
        }
        folder.set(path[0], entry);
    }
    let mut info = Entry::dict();
    info.set("name", "new");
    info.set("piece length", i64::try_from(piece_length).unwrap());
    info.set("meta version", 2);
    info.set("file tree", folder);
    let mut root = Entry::dict();
    root.set("info", info);
    root.set("piece layers", layers);
    root
}

/// A computer with a client.
pub struct Computer {
    pub address: SocketAddr,
    pub client: Client,
    /// The files, with the name of the folder first.
    pub disk: BTreeMap<String, Vec<u8>>,
    /// The files as they are after a crash.
    pub safe: BTreeMap<String, Vec<u8>>,
    /// The files with their final names.
    pub finished: BTreeSet<String>,
    pub saved: BTreeMap<String, Vec<u8>>,
    pub reports: Vec<Report>,
    /// The bytes that this computer can send in a second.
    pub speed: Option<u64>,
    /// The number of bytes that the disk can take, and the number that it promises.
    pub space: Option<usize>,
    pub room: u64,
    /// The torrents with open files.
    open: BTreeMap<InfoHash, (String, Vec<String>)>,
    links: BTreeMap<Key, End>,
    free: Duration,
    pub written: usize,
}

/// The other end of a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum End {
    Computer(usize, Key),
    Stranger(usize, u64),
}

/// A program that does not follow the protocol, or only a part of it.
pub trait Stranger {
    /// Returns the bytes for a new connection of a client.
    fn start(&mut self) -> Vec<u8> {
        Vec::new()
    }
    /// Returns the answer to bytes from a client.
    fn hear(&mut self, bytes: &[u8]) -> Vec<u8>;
    /// Returns bytes that nobody has asked for, once in each second.
    fn talk(&mut self) -> Vec<u8> {
        Vec::new()
    }
}

enum Event {
    Accept { to: usize, from: SocketAddr, key: Key, computer: usize },
    Refused { to: usize, key: Key },
    Bytes { to: usize, key: Key, bytes: Bytes },
    Sent { to: usize, key: Key, count: u64 },
    Closed { to: usize, key: Key },
    Datagram { to: SocketAddr, from: SocketAddr, bytes: Bytes },
    ToStranger { stranger: usize, link: u64, bytes: Bytes },
    Talk { stranger: usize },
}

#[derive(Default)]
pub struct World {
    pub now: Duration,
    pub computers: Vec<Computer>,
    pub strangers: Vec<(SocketAddr, Box<dyn Stranger>)>,
    /// The clients that are connected to each stranger.
    guests: BTreeMap<(usize, u64), (usize, Key)>,
    pub tracker: Tracker,
    events: BTreeMap<(Duration, u64), Event>,
    count: u64,
    /// All addresses that a client has tried to reach.
    pub tried: BTreeSet<SocketAddr>,
}

/// A tracker for HTTP and UDP at the name `tracker`.
#[derive(Default)]
pub struct Tracker {
    pub peers: BTreeMap<Vec<u8>, BTreeSet<SocketAddr>>,
    /// The announcements in their order, as the text of the query or of the number of the event.
    pub heard: Vec<String>,
    pub fails: bool,
}

pub fn tracker_address() -> SocketAddr {
    "10.9.9.9:80".parse().unwrap()
}

impl Tracker {
    fn note(&mut self, hash: &[u8], peer: SocketAddr, is_over: bool) -> Vec<SocketAddr> {
        let peers = self.peers.entry(hash.to_vec()).or_default();
        let others = peers.iter().copied().filter(|other| *other != peer).collect();
        if is_over {
            peers.remove(&peer)
        } else {
            peers.insert(peer)
        };
        others
    }

    fn http(&mut self, query: &str, from: SocketAddr) -> Result<Bytes, String> {
        if self.fails {
            return Err("The connection was refused".into());
        }
        self.heard.push(query.to_owned());
        let value = |key: &str| {
            let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            pairs.find(|(name, _)| *name == key).map(|(_, value)| value.to_owned())
        };
        let hash = decode_percent(&value("info_hash").unwrap());
        let peer = SocketAddr::new(from.ip(), value("port").unwrap().parse().unwrap());
        let others = self.note(&hash, peer, value("event").as_deref() == Some("stopped"));
        let mut compact = Vec::new();
        for peer in &others {
            write_endpoint(peer, &mut compact);
        }
        let mut answer = Entry::dict();
        answer.set("interval", 1800);
        answer.set("peers", compact);
        Ok(answer.encode().into())
    }

    fn udp(&mut self, bytes: &[u8], from: SocketAddr) -> Option<Bytes> {
        let mut answer = BytesMut::new();
        let number = bytes.get(12..16)?;
        if bytes.len() == 16 {
            answer.put_u32(0);
            answer.put_slice(number);
            answer.put_u64(77);
        } else {
            assert_eq!(bytes[..8], 77_u64.to_be_bytes());
            let event = u32::from_be_bytes(bytes[80..84].try_into().unwrap());
            self.heard.push(event.to_string());
            let port = u16::from_be_bytes(bytes[96..98].try_into().unwrap());
            let others = self.note(&bytes[16..36], SocketAddr::new(from.ip(), port), event == 3);
            answer.put_u32(1);
            answer.put_slice(number);
            for number in [1800, 0, 0] {
                answer.put_u32(number);
            }
            let mut compact = Vec::new();
            for peer in &others {
                write_endpoint(peer, &mut compact);
            }
            answer.put_slice(&compact);
        }
        Some(answer.freeze())
    }
}

fn decode_percent(text: &str) -> Vec<u8> {
    let (mut bytes, mut rest) = (Vec::new(), text.as_bytes());
    while let Some((first, after)) = rest.split_first() {
        if *first == b'%' {
            bytes.push(u8::from_str_radix(str::from_utf8(&after[..2]).unwrap(), 16).unwrap());
            rest = &after[2..];
        } else {
            bytes.push(*first);
            rest = after;
        }
    }
    bytes
}

pub fn quiet() -> Settings {
    Settings { has_table: false, routers: Vec::new(), ratio: None, ..Settings::default() }
}

impl World {
    /// Adds a computer, and returns its number.
    pub fn add(&mut self, settings: Settings) -> usize {
        self.add_with(settings, LOCAL)
    }

    pub fn add_with(&mut self, settings: Settings, filter: Filter) -> usize {
        let number = self.computers.len();
        let address = SocketAddr::from(([10, 0, u8::try_from(number).unwrap(), 1], PORT));
        let random = fastrand::Rng::with_seed(number as u64 + 1);
        self.computers.push(Computer {
            address,
            client: Client::new(settings, filter, PORT, random),
            disk: BTreeMap::new(),
            safe: BTreeMap::new(),
            finished: BTreeSet::new(),
            saved: BTreeMap::new(),
            reports: Vec::new(),
            speed: None,
            space: None,
            room: u64::MAX,
            open: BTreeMap::new(),
            links: BTreeMap::new(),
            free: Duration::ZERO,
            written: 0,
        });
        number
    }

    /// Adds a computer that has all files of a torrent and gives them to others.
    pub fn add_seed(&mut self, sample: &Sample) -> usize {
        let seed = self.add(quiet());
        self.fill_disk(seed, sample);
        self.start_seed(seed, sample);
        seed
    }

    /// Starts a torrent whose files are already on the disk.
    pub fn start_seed(&mut self, computer: usize, sample: &Sample) {
        let client = &mut self.computers[computer].client;
        let options = Options { is_paused: true, ..Options::default() };
        let hash = client.add(sample.addition(), options, self.now).unwrap();
        client.check(hash, self.now);
        client.resume(hash, self.now);
    }

    pub fn fill_disk(&mut self, computer: usize, sample: &Sample) {
        for (path, content) in &sample.files {
            let path = format!("{}/{path}", sample.name);
            self.computers[computer].disk.insert(path, content.clone());
        }
    }

    pub fn start(&mut self, computer: usize, addition: Addition) -> InfoHash {
        let client = &mut self.computers[computer].client;
        client.add(addition, Options::default(), self.now).unwrap()
    }

    pub fn add_stranger(&mut self, stranger: impl Stranger + 'static) -> SocketAddr {
        self.add_boxed(Box::new(stranger))
    }

    pub fn add_boxed(&mut self, stranger: Box<dyn Stranger>) -> SocketAddr {
        let number = self.strangers.len();
        let address = SocketAddr::from(([10, 1, u8::try_from(number).unwrap(), 1], PORT));
        self.strangers.push((address, stranger));
        self.later(Duration::from_secs(1), Event::Talk { stranger: number });
        address
    }

    /// Adds an address to the peers that the tracker names.
    pub fn name_peer(&mut self, hash: InfoHash, peer: SocketAddr) {
        self.tracker.peers.entry(hash.0.to_vec()).or_default().insert(peer);
    }

    fn later(&mut self, delay: Duration, event: Event) {
        self.count += 1;
        self.events.insert((self.now + delay, self.count), event);
    }

    /// Lets a time pass.
    pub fn run(&mut self, time: Duration) {
        let end = self.now + time;
        self.run_until(end, |_| false);
    }

    /// Lets time pass until something is true. Returns the time that was necessary.
    pub fn wait(&mut self, longest: Duration, is_over: impl Fn(&Self) -> bool) -> Duration {
        let start = self.now;
        assert!(self.run_until(start + longest, is_over), "nothing happened in {longest:?}");
        self.now.saturating_sub(start)
    }

    /// Waits until a computer has the correct content of a torrent.
    pub fn wait_for(&mut self, computer: usize, sample: &Sample, longest: Duration) -> Duration {
        let hash = sample.hash();
        let time = self.wait(longest, |world| {
            let torrent = world.computers[computer].client.torrent(hash).unwrap();
            torrent.is_complete() && matches!(torrent.phase, Phase::Running)
        });
        self.check_disk(computer, sample);
        time
    }

    /// Ends a client and starts it again with what it has saved.
    pub fn restart(&mut self, number: usize, settings: Settings, is_sudden: bool) {
        let now = self.now;
        let computer = &mut self.computers[number];
        if !is_sudden {
            computer.client.end(now);
            while let Some(action) = self.computers[number].client.next_action() {
                self.act_one(number, action);
            }
        }
        let links = std::mem::take(&mut self.computers[number].links);
        for end in links.into_values() {
            match end {
                End::Computer(to, key) => self.later(LATENCY, Event::Closed { to, key }),
                End::Stranger(stranger, link) => _ = self.guests.remove(&(stranger, link)),
            }
        }
        // The rest of the old connections is not for the new client.
        self.events.retain(|_, event| match event {
            Event::Accept { computer, .. } => *computer != number,
            Event::Refused { to, .. }
            | Event::Bytes { to, .. }
            | Event::Sent { to, .. }
            | Event::Closed { to, .. } => *to != number,
            _ => true,
        });
        let computer = &mut self.computers[number];
        if is_sudden {
            computer.disk = computer.safe.clone();
        }
        computer.open.clear();
        computer.client = Client::new(settings, LOCAL, PORT, fastrand::Rng::with_seed(99));
        computer.client.restore(|name| computer.saved.get(name).cloned(), now);
    }

    pub fn check_disk(&self, computer: usize, sample: &Sample) {
        for (path, content) in &sample.files {
            let path = format!("{}/{path}", sample.name);
            let found = self.computers[computer].disk.get(&path);
            assert!(found == Some(content), "{path} is wrong");
            assert!(self.computers[computer].finished.contains(&path), "{path} is not complete");
        }
    }

    fn run_until(&mut self, end: Duration, is_over: impl Fn(&Self) -> bool) -> bool {
        loop {
            self.act();
            if is_over(self) {
                return true;
            }
            let timeouts = self.computers.iter().filter_map(|computer| computer.client.timeout());
            let event = self.events.first_key_value().map(|((time, _), _)| *time);
            let next = timeouts.chain(event).min().unwrap_or(end).max(self.now);
            if next >= end {
                self.now = end;
                return false;
            }
            self.now = next;
            while let Some(entry) = self.events.first_entry() {
                if entry.key().0 > self.now {
                    break;
                }
                let event = entry.remove();
                self.happen(event);
            }
            for computer in &mut self.computers {
                if computer.client.timeout().is_some_and(|time| time <= self.now) {
                    computer.client.work(self.now);
                    let next = computer.client.timeout();
                    assert!(next.is_none_or(|next| next > self.now), "the client does not wait");
                }
            }
        }
    }

    fn happen(&mut self, event: Event) {
        let now = self.now;
        match event {
            Event::Accept { to, from, key, computer } => {
                let other = self.computers[to].client.accept(from, now);
                let Some(other) = other else {
                    return self.later(LATENCY, Event::Refused { to: computer, key });
                };
                self.computers[to].links.insert(other, End::Computer(computer, key));
                self.computers[computer].links.insert(key, End::Computer(to, other));
                self.computers[computer].client.connected(key, now);
            }
            Event::Refused { to, key } => self.computers[to].client.closed(key, now),
            Event::Bytes { to, key, bytes } => {
                if self.computers[to].links.contains_key(&key) {
                    self.computers[to].client.received(key, &bytes, now);
                }
            }
            Event::Sent { to, key, count } => self.computers[to].client.sent(key, count, now),
            Event::Closed { to, key } => {
                if self.computers[to].links.remove(&key).is_some() {
                    self.computers[to].client.closed(key, now);
                }
            }
            Event::Datagram { to, from, bytes } => {
                if to == tracker_address() {
                    if let Some(bytes) =
                        self.tracker.udp(&bytes, from).filter(|_| !self.tracker.fails)
                    {
                        self.later(LATENCY, Event::Datagram { to: from, from: to, bytes });
                    }
                } else if let Some(computer) =
                    self.computers.iter_mut().find(|one| one.address == to)
                {
                    computer.client.datagram(from, &bytes, now);
                }
            }
            Event::ToStranger { stranger, link, bytes } => {
                let answer = self.strangers[stranger].1.hear(&bytes);
                self.answer(stranger, link, answer);
            }
            Event::Talk { stranger } => {
                let links = self.guests.keys().filter(|(number, _)| *number == stranger);
                for (_, link) in links.copied().collect::<Vec<_>>() {
                    let bytes = self.strangers[stranger].1.talk();
                    self.answer(stranger, link, bytes);
                }
                self.later(Duration::from_secs(1), Event::Talk { stranger });
            }
        }
    }

    fn answer(&mut self, stranger: usize, link: u64, bytes: Vec<u8>) {
        if let Some((to, key)) = self.guests.get(&(stranger, link)).copied()
            && !bytes.is_empty()
        {
            self.later(LATENCY, Event::Bytes { to, key, bytes: bytes.into() });
        }
    }

    /// Does what the clients need.
    fn act(&mut self) {
        for number in 0..self.computers.len() {
            while let Some(action) = self.computers[number].client.next_action() {
                self.act_one(number, action);
            }
        }
    }

    fn act_one(&mut self, number: usize, action: Action) {
        let now = self.now;
        let own = self.computers[number].address;
        match action {
            Action::Connect { key, address } => {
                self.tried.insert(address);
                if let Some(to) = self.computers.iter().position(|one| one.address == address) {
                    let from = SocketAddr::new(own.ip(), 40_000);
                    self.later(LATENCY, Event::Accept { to, from, key, computer: number });
                } else if let Some(to) = self.strangers.iter().position(|one| one.0 == address) {
                    self.count += 1;
                    let link = self.count;
                    self.guests.insert((to, link), (number, key));
                    self.computers[number].links.insert(key, End::Stranger(to, link));
                    self.computers[number].client.connected(key, now);
                    let bytes = self.strangers[to].1.start();
                    self.answer(to, link, bytes);
                } else {
                    self.later(LATENCY, Event::Refused { to: number, key });
                }
            }
            Action::Send { key, bytes } => {
                let count = bytes.len() as u64;
                let computer = &mut self.computers[number];
                let time = computer.speed.map_or(0, |speed| count * 1_000_000 / speed);
                computer.free = computer.free.max(now) + Duration::from_micros(time);
                let delay = computer.free.saturating_sub(now);
                match computer.links.get(&key) {
                    Some(End::Computer(to, other)) => {
                        let (to, key) = (*to, *other);
                        self.later(delay + LATENCY, Event::Bytes { to, key, bytes });
                    }
                    Some(End::Stranger(stranger, link)) => {
                        let (stranger, link) = (*stranger, *link);
                        self.later(delay + LATENCY, Event::ToStranger { stranger, link, bytes });
                    }
                    None => return,
                }
                self.later(delay, Event::Sent { to: number, key, count });
            }
            Action::Close { key } => match self.computers[number].links.remove(&key) {
                Some(End::Computer(to, key)) => {
                    let delay = self.computers[number].free.saturating_sub(now) + LATENCY;
                    self.later(delay, Event::Closed { to, key });
                }
                Some(End::Stranger(stranger, link)) => _ = self.guests.remove(&(stranger, link)),
                None => {}
            },
            Action::Datagram { to, bytes } => {
                self.tried.insert(to);
                self.later(LATENCY, Event::Datagram { to, from: own, bytes });
            }
            Action::Resolve { job, host, port } => {
                let address = host.parse::<IpAddr>().ok();
                let address = address.or((host == "tracker").then(|| tracker_address().ip()));
                let result = address.map(|address| vec![SocketAddr::new(address, port)]);
                let result = result.ok_or_else(|| "There is no computer with this name".into());
                self.computers[number].client.resolved(job, result, now);
            }
            Action::Fetch { job, url } => {
                let result = if url.host_str() == Some("tracker") {
                    self.tracker.http(url.query().unwrap_or_default(), own)
                } else {
                    Err("There is no computer with this name".into())
                };
                self.computers[number].client.fetched(job, result, now);
            }
            _ => self.computers[number].act(action, now),
        }
    }
}

impl Computer {
    fn act(&mut self, action: Action, now: Duration) {
        match action {
            Action::Open { hash, place } => {
                let name = place.known.clone().unwrap_or(place.name);
                let paths =
                    place.files.iter().map(|file| format!("{name}/{}", file.path.join("/")));
                let paths: Vec<_> = paths.collect();
                let sizes =
                    paths.iter().map(|path| self.disk.get(path).map(|file| file.len() as u64));
                let sizes = sizes.collect();
                let finished = paths.iter().enumerate();
                let finished = finished.filter(|(_, path)| self.finished.contains(*path));
                let finished = finished.map(|(file, _)| file).collect();
                let opened = Opened { name: name.clone(), sizes, finished, free: self.room };
                self.open.insert(hash, (name, paths));
                self.client.opened(hash, Ok(opened), now);
            }
            Action::Read { hash, piece, begin, parts } => {
                let mut content = Vec::new();
                let mut is_there = true;
                for Part { file, start, length } in parts {
                    let (start, length) = (usize::try_from(start).unwrap(), length as usize);
                    let path = file.map(|file| &self.open[&hash].1[file]);
                    match path.map(|path| {
                        self.disk.get(path).and_then(|file| file.get(start..start + length))
                    }) {
                        Some(Some(part)) => content.extend(part),
                        Some(None) => is_there = false,
                        None => content.resize(content.len() + length, 0),
                    }
                }
                let result = is_there.then(|| content.into());
                let result = result.ok_or_else(|| "A file of the torrent is missing".to_owned());
                self.client.read(hash, (piece, begin), result, now);
            }
            Action::Write { hash, piece, parts } => {
                for (part, bytes) in parts {
                    self.written += bytes.len();
                    if self.space.is_some_and(|space| self.written > space) {
                        let error = "There is no space on the disk".to_owned();
                        return self.client.written(hash, piece, Err(error), now);
                    }
                    let path = self.open[&hash].1[part.file.unwrap()].clone();
                    let file = self.disk.entry(path).or_default();
                    let (start, length) = (usize::try_from(part.start).unwrap(), bytes.len());
                    file.resize(file.len().max(start + length), 0);
                    file[start..start + length].copy_from_slice(&bytes);
                }
                self.client.written(hash, piece, Ok(()), now);
            }
            Action::Finish { hash, file } => {
                let path = self.open[&hash].1[file].clone();
                self.disk.entry(path.clone()).or_default();
                assert!(self.finished.insert(path), "a file is complete only once");
            }
            Action::Leave { hash } => assert!(self.open.remove(&hash).is_some()),
            Action::Delete { place, .. } => {
                let start = format!("{}/", place.known.unwrap());
                self.disk.retain(|path, _| !path.starts_with(&start));
            }
            Action::Save { name, value, after } => {
                if after.is_some() {
                    self.safe.clone_from(&self.disk);
                }
                self.saved.insert(name, value.to_vec());
            }
            Action::Erase { name } => _ = self.saved.remove(&name),
            Action::Report(report) => self.reports.push(report),
            other => panic!("unexpected {other:?}"),
        }
    }

    pub fn torrent(&self, sample: &Sample) -> &wasm_plugin_bittorrent::Torrent {
        self.client.torrent(sample.hash()).unwrap()
    }
}

/// Returns the answer to a message of the client.
type Behavior = Box<dyn FnMut(&Sample, Message) -> Vec<Message>>;

/// A peer that speaks the protocol, and that a test can change.
pub struct Fake {
    pub sample: Sample,
    id: PeerId,
    pub handshake: bool,
    /// The messages after the handshake.
    pub greeting: Vec<Message>,
    pub answer: Behavior,
    /// Returns the messages of each second.
    pub talk: Box<dyn FnMut() -> Vec<Message>>,
    buffer: BytesMut,
    greeted: bool,
}

/// The numbers of the extensions of the client.
pub const NUMBERS: Numbers = Numbers { peers: 1, metadata: 2 };

impl Fake {
    /// Returns a peer that has all pieces and sends the correct ones.
    pub fn honest(sample: &Sample) -> Self {
        Self {
            sample: sample.clone(),
            id: std::array::from_fn(|_| fastrand::u8(..)),
            handshake: true,
            greeting: vec![Message::HaveAll, Message::Unchoke],
            answer: Box::new(|sample, message| match message {
                Message::Request(block) => vec![piece(sample, block)],
                _ => Vec::new(),
            }),
            talk: Box::new(Vec::new),
            buffer: BytesMut::new(),
            greeted: false,
        }
    }

    /// Changes the answers.
    pub fn answers(
        mut self,
        answer: impl FnMut(&Sample, Message) -> Vec<Message> + 'static,
    ) -> Self {
        self.answer = Box::new(answer);
        self
    }

    pub fn talks(mut self, talk: impl FnMut() -> Vec<Message> + 'static) -> Self {
        self.talk = Box::new(talk);
        self
    }

    pub fn greets(mut self, greeting: Vec<Message>) -> Self {
        self.greeting = greeting;
        self
    }
}

/// Returns the correct answer to a request.
pub fn piece(sample: &Sample, block: Block) -> Message {
    let Block { piece, begin, length } = block;
    let content = sample.piece(piece)[begin as usize..(begin + length) as usize].to_vec();
    Message::Piece { piece, begin, content: content.into() }
}

fn write(messages: &[Message]) -> Vec<u8> {
    messages.iter().flat_map(|message| message.write(NUMBERS)).collect()
}

impl Stranger for Fake {
    fn start(&mut self) -> Vec<u8> {
        (self.buffer, self.greeted) = (BytesMut::new(), false);
        if !self.handshake {
            return Vec::new();
        }
        let (hash, id) = (self.sample.hash(), self.id);
        let handshake =
            Handshake { hash, id, has_extensions: true, is_fast: true, has_table: false };
        [handshake.write().to_vec(), write(&self.greeting)].concat()
    }

    fn hear(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.buffer.extend_from_slice(bytes);
        if !self.greeted {
            self.greeted = Handshake::take(&mut self.buffer).unwrap().is_some();
        }
        let mut answer = Vec::new();
        while self.greeted
            && let Some(message) = Message::take(&mut self.buffer, 1000).unwrap()
        {
            answer.extend((self.answer)(&self.sample, message));
        }
        write(&answer)
    }

    fn talk(&mut self) -> Vec<u8> {
        write(&(self.talk)())
    }
}
