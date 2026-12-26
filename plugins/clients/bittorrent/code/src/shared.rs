//! The settings, limits and tasks that all torrents of the client share.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::net::SocketAddr;
use std::time::Duration;

use bytes::Bytes;
use url::Url;

use crate::address::Filter;
use crate::hash::InfoHash;
use crate::layout::Part;
use crate::limit::Bucket;
use crate::metainfo::File;
use crate::peer::Peer;
use crate::picker::{Budget, Key};
use crate::tracker::Announcement;
use crate::upload::Cache;
use crate::wire::Message;

/// The memory for pieces that are not on the disk yet, in bytes.
const MEMORY: u64 = 64 * 1024 * 1024;
/// The first nodes of the hash table. They only name other nodes.
const ROUTERS: [(&str, u16); 3] = [
    ("dht.libtorrent.org", 25_401),
    ("dht.transmissionbt.com", 6881),
    ("router.bittorrent.com", 6881),
];

/// The choices of the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The highest speeds in bytes for each second.
    pub down: Option<u64>,
    pub up: Option<u64>,
    /// The maximum number of connections, and the one for each torrent.
    pub connections: usize,
    pub connections_each: usize,
    /// The part of a torrent in percent that the client uploads before it stops.
    pub ratio: Option<u32>,
    /// Whether the client uses the distributed hash table.
    pub has_table: bool,
    pub routers: Vec<(String, u16)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            down: None,
            up: None,
            connections: 200,
            connections_each: 50,
            ratio: Some(200),
            has_table: true,
            routers: ROUTERS.map(|(name, port)| (name.to_owned(), port)).to_vec(),
        }
    }
}

/// Something that the client needs from its surroundings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open a connection. The answer is `connected` or `closed`.
    Connect {
        key: Key,
        address: SocketAddr,
    },
    /// Send bytes to a peer. The answer is `sent`.
    Send {
        key: Key,
        bytes: Bytes,
    },
    Close {
        key: Key,
    },
    /// Send a message over UDP.
    Datagram {
        to: SocketAddr,
        bytes: Bytes,
    },
    /// Look up a name. The answer is `resolved`.
    Resolve {
        job: u64,
        host: String,
        port: u16,
    },
    /// Get the answer of an HTTP tracker. The answer is `fetched`.
    Fetch {
        job: u64,
        url: Url,
    },
    /// Open the files of a torrent. The answer is `opened`.
    Open {
        hash: InfoHash,
        place: Place,
    },
    /// Read a part of a piece. The answer is `read`.
    Read {
        hash: InfoHash,
        piece: u32,
        begin: u32,
        parts: Vec<Part>,
    },
    /// Write a piece. The answer is `written`.
    Write {
        hash: InfoHash,
        piece: u32,
        parts: Vec<(Part, Bytes)>,
    },
    /// Move a file to its final name, because all of it is written.
    Finish {
        hash: InfoHash,
        file: usize,
    },
    /// Close the files of a torrent.
    Leave {
        hash: InfoHash,
    },
    /// Delete the files of a torrent, which are closed.
    Delete {
        hash: InfoHash,
        place: Place,
    },
    /// Keep a value until the next start. The files of the torrent `after` have to be safe on the
    /// disk before that.
    Save {
        name: String,
        value: Bytes,
        after: Option<InfoHash>,
    },
    Erase {
        name: String,
    },
    Report(Report),
}

/// The place of the files of a torrent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The name of the torrent. Another person has chosen it.
    pub name: String,
    pub has_folder: bool,
    pub files: Vec<File>,
    /// The name on the disk from an earlier `opened`.
    pub known: Option<String>,
}

/// The answer to [`Action::Open`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    /// The name of the file or the folder on the disk.
    pub name: String,
    /// The size of each file that is there.
    pub sizes: Vec<Option<u64>>,
    /// The files with their final names.
    pub finished: BTreeSet<usize>,
    /// The space on the disk for the client, in bytes.
    pub free: u64,
}

/// News for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    /// The files of a magnet link are known.
    Described(InfoHash),
    Complete(InfoHash),
    /// The client has given enough to others and stops.
    Shared(InfoHash),
    Failed(InfoHash, String),
}

/// A task that the surroundings do for the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    /// An announcement to a tracker of a torrent.
    Announce { hash: InfoHash, tracker: usize },
    /// Looking up a node of the hash table.
    Node,
}

#[derive(Clone, Copy, Debug)]
pub struct Link {
    /// The torrent, which a peer that connects names in its first message.
    pub hash: Option<InfoHash>,
    pub is_open: bool,
}

#[derive(Debug)]
pub struct Shared {
    pub now: Duration,
    pub settings: Settings,
    pub filter: Filter,
    /// The port for connections of peers.
    pub port: u16,
    pub random: fastrand::Rng,
    pub actions: VecDeque<Action>,
    pub down: Bucket,
    pub up: Bucket,
    /// Whether a torrent waits because of a limit.
    pub waits_down: bool,
    pub waits_up: bool,
    pub budget: Budget,
    pub cache: Cache,
    pub links: BTreeMap<Key, Link>,
    pub jobs: BTreeMap<u64, Job>,
    /// The announcements over UDP that wait for the address of the tracker.
    pub exchanges: BTreeMap<u64, (Url, Announcement)>,
    /// Addresses for the hash table, and torrents that look for peers there.
    pub nodes: Vec<SocketAddr>,
    pub lookups: BTreeSet<InfoHash>,
    last: u64,
}

impl Shared {
    pub fn new(settings: Settings, filter: Filter, port: u16, random: fastrand::Rng) -> Self {
        let mut shared = Self {
            now: Duration::ZERO,
            settings: settings.clone(),
            filter,
            port,
            random,
            actions: VecDeque::new(),
            down: Bucket::default(),
            up: Bucket::default(),
            waits_down: false,
            waits_up: false,
            budget: Budget::new(MEMORY),
            cache: Cache::default(),
            links: BTreeMap::new(),
            jobs: BTreeMap::new(),
            exchanges: BTreeMap::new(),
            nodes: Vec::new(),
            lookups: BTreeSet::new(),
            last: 0,
        };
        shared.set(settings);
        shared
    }

    pub fn set(&mut self, settings: Settings) {
        self.down.set_limit(settings.down);
        self.up.set_limit(settings.up);
        self.settings = settings;
    }

    /// Returns a number that was not used before.
    pub fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    pub fn act(&mut self, action: Action) {
        self.actions.push_back(action);
    }

    pub fn report(&mut self, report: Report) {
        self.act(Action::Report(report));
    }

    /// Returns the number of connections that wait for an answer.
    pub fn opening(&self) -> usize {
        self.links.values().filter(|link| !link.is_open).count()
    }

    pub fn send(&mut self, key: Key, peer: &mut Peer, message: &Message) {
        self.send_bytes(key, peer, message.write(peer.numbers));
    }

    pub fn send_bytes(&mut self, key: Key, peer: &mut Peer, bytes: Bytes) {
        peer.unsent += bytes.len() as u64;
        peer.spoke = self.now;
        self.act(Action::Send { key, bytes });
    }
}
