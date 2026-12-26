//! The state of a connection to a peer, and the addresses of the peers of a torrent.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use bytes::{Bytes, BytesMut};

use crate::address::Filter;
use crate::bits::Bits;
use crate::hash::BLOCK;
use crate::limit::Rate;
use crate::picker::Key;
use crate::wire::{Block, Message, Numbers, PeerId};

/// The maximum number of addresses in memory for each torrent.
const MOST_CONTACTS: usize = 1000;
/// The maximum number of banned addresses in memory for each torrent.
const MOST_BANNED: usize = 10_000;
/// The number of pieces that a peer can name before the metadata is here.
const MOST_EARLY: usize = 10_000;
/// The number of requests that wait for a peer at the start, and at most.
const FEWEST_REQUESTS: usize = 4;
const MOST_REQUESTS: usize = 500;
/// The number of requests that a peer keeps if it does not say it.
const REQUESTS: usize = 250;
/// The pause after the first failed connection. Each further failure doubles it.
const PAUSE: Duration = Duration::from_secs(30);
const MOST_FAILURES: u32 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Connecting,
    /// The peer has not sent its first message.
    Greeting,
    Ready,
}

/// The pieces of a peer before the metadata is here.
#[derive(Clone, Debug, Default)]
pub struct Early {
    bits: Bytes,
    has_all: bool,
    pieces: Vec<u32>,
}

impl Early {
    /// Notes a message about pieces. Returns `false` if there are too many.
    pub fn note(&mut self, message: &Message) -> bool {
        match message {
            Message::HaveAll => self.has_all = true,
            Message::Bitfield(bits) => self.bits = bits.clone(),
            Message::Have(piece) => self.pieces.push(*piece),
            _ => {}
        }
        self.pieces.len() <= MOST_EARLY
    }

    /// Returns the pieces, or `None` if the torrent does not have them.
    pub fn read(&self, count: u32) -> Option<Bits> {
        if self.has_all {
            return Some(Bits::full(count));
        }
        let mut bits =
            if self.bits.is_empty() { Bits::new(count) } else { Bits::read(&self.bits, count)? };
        for piece in &self.pieces {
            if *piece >= count {
                return None;
            }
            bits.insert(*piece);
        }
        Some(bits)
    }
}

/// The metadata that a peer sends.
#[derive(Clone, Debug)]
pub struct Fetch {
    pub size: u32,
    pub content: BytesMut,
    /// The number of requested parts.
    pub asked: u32,
    pub since: Duration,
}

/// A connection to a peer.
#[derive(Debug)]
#[expect(clippy::struct_excessive_bools, reason = "the protocol has these states")]
pub struct Peer {
    pub address: SocketAddr,
    pub is_incoming: bool,
    pub stage: Stage,
    /// The time when the stage started.
    pub since: Duration,
    pub buffer: BytesMut,
    pub id: PeerId,
    pub is_fast: bool,
    /// Whether the peer has sent [`Message::Hello`].
    pub has_said_hello: bool,
    pub numbers: Numbers,
    pub client: Option<String>,
    /// The port where the peer accepts connections.
    pub port: Option<u16>,
    pub most_requests: usize,
    /// Whether the peer knows which pieces this client has.
    pub is_introduced: bool,
    pub early: Early,
    pub bits: Option<Bits>,
    /// Whether the peer refuses the requests of this client.
    pub refuses: bool,
    /// Whether the peer wants pieces.
    pub is_interested: bool,
    /// Whether this client refuses the requests of the peer.
    pub is_refused: bool,
    /// Whether this client has asked for pieces.
    pub is_wanted: bool,
    /// The blocks that the peer still has to send, with the times of the requests.
    pub asked: Vec<(Block, Duration)>,
    /// The number of blocks that can still arrive although the client does not wait for them.
    pub late: usize,
    /// The blocks that the peer waits for.
    pub queue: VecDeque<Block>,
    /// The number of bytes that are not on their way yet.
    pub unsent: u64,
    pub down: Rate,
    pub up: Rate,
    pub received: u64,
    pub sent: u64,
    pub heard: Duration,
    pub spoke: Duration,
    /// The time of the last block from the peer.
    pub delivered: Duration,
    /// Whether the peer has not answered requests for a long time.
    pub is_slow: bool,
    /// The time when the client looks for a block again after it has found none.
    pub rests: Duration,
    pub fetch: Option<Fetch>,
    /// Whether the peer does not send the metadata.
    pub lacks_metadata: bool,
    /// The number of parts of the metadata that the peer has got.
    pub metadata_sent: u32,
    /// The peers that this peer knows from this client.
    pub told: BTreeSet<SocketAddr>,
    pub told_at: Duration,
    /// The time of the last list of peers from the peer.
    pub listed: Option<Duration>,
}

impl Peer {
    pub fn new(address: SocketAddr, is_incoming: bool, now: Duration) -> Self {
        Self {
            address,
            is_incoming,
            stage: if is_incoming { Stage::Greeting } else { Stage::Connecting },
            since: now,
            buffer: BytesMut::new(),
            id: [0; 20],
            is_fast: false,
            has_said_hello: false,
            numbers: Numbers::default(),
            client: None,
            port: (!is_incoming).then_some(address.port()),
            most_requests: REQUESTS,
            is_introduced: false,
            early: Early::default(),
            bits: None,
            refuses: true,
            is_interested: false,
            is_refused: true,
            is_wanted: false,
            asked: Vec::new(),
            late: 0,
            queue: VecDeque::new(),
            unsent: 0,
            down: Rate::default(),
            up: Rate::default(),
            received: 0,
            sent: 0,
            heard: now,
            spoke: now,
            delivered: now,
            is_slow: false,
            rests: now,
            fetch: None,
            lacks_metadata: false,
            metadata_sent: 0,
            told: BTreeSet::new(),
            told_at: now,
            listed: None,
        }
    }

    /// Returns the address where others can connect to the peer.
    pub fn contact(&self) -> Option<SocketAddr> {
        self.port.map(|port| SocketAddr::new(self.address.ip(), port))
    }

    /// Returns the number of requests that keep the connection busy. More of them would keep blocks from
    /// faster peers.
    pub fn target(&self, now: Duration) -> usize {
        if self.is_slow {
            return 1;
        }
        let each_second = usize::try_from(self.down.get(now) / u64::from(BLOCK)).unwrap_or(0);
        (each_second * 3 / 2 + FEWEST_REQUESTS).min(self.most_requests).clamp(1, MOST_REQUESTS)
    }

    pub fn is_seed(&self) -> bool {
        self.bits.as_ref().is_some_and(Bits::is_full)
    }
}

/// The origin of the address of a peer. The first ones are the best.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    User,
    Tracker,
    /// The peer has opened a connection.
    Itself,
    Table,
    Peer,
}

#[derive(Clone, Copy, Debug)]
struct Contact {
    source: Source,
    failures: u32,
    next: Duration,
    is_connected: bool,
}

/// The addresses of the peers of a torrent.
#[derive(Clone, Debug, Default)]
pub struct Contacts {
    all: BTreeMap<SocketAddr, Contact>,
    banned: BTreeSet<IpAddr>,
}

impl Contacts {
    pub fn add(&mut self, address: SocketAddr, source: Source, filter: Filter) {
        let address = SocketAddr::new(address.ip().to_canonical(), address.port());
        let is_new = !self.all.contains_key(&address);
        if !filter.allows(address) || self.is_banned(address.ip()) || !is_new {
            return;
        }
        if self.all.len() >= MOST_CONTACTS {
            let free = self.all.iter().filter(|(_, contact)| !contact.is_connected);
            let worst = free.max_by_key(|(_, contact)| (contact.failures, contact.source));
            let Some((worst, contact)) = worst.map(|(address, contact)| (*address, *contact))
            else {
                return;
            };
            if contact.failures == 0 && contact.source < source {
                return;
            }
            self.all.remove(&worst);
        }
        let (failures, next, is_connected) = (0, Duration::ZERO, false);
        self.all.insert(address, Contact { source, failures, next, is_connected });
    }

    pub fn has(&self, address: SocketAddr) -> bool {
        self.all.contains_key(&address)
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    /// Returns an address for a new connection.
    pub fn next(&mut self, now: Duration, random: &mut fastrand::Rng) -> Option<SocketAddr> {
        let ready = self.all.iter().filter(|(_, contact)| {
            !contact.is_connected && contact.next <= now && contact.failures < MOST_FAILURES
        });
        let order = |contact: &Contact, random: &mut fastrand::Rng| {
            (contact.failures, contact.source, random.u32(..))
        };
        let next = ready.min_by_key(|(_, contact)| order(contact, random));
        let next = next.map(|(address, _)| *address)?;
        self.connect(next);
        Some(next)
    }

    pub fn connect(&mut self, address: SocketAddr) {
        if let Some(contact) = self.all.get_mut(&address) {
            contact.is_connected = true;
        }
    }

    /// Notes the end of a connection.
    pub fn close(&mut self, address: SocketAddr, was_useful: bool, now: Duration) {
        if let Some(contact) = self.all.get_mut(&address) {
            contact.is_connected = false;
            contact.failures = if was_useful { 1 } else { contact.failures + 1 };
            contact.next = now + PAUSE * 2_u32.pow(contact.failures.min(MOST_FAILURES) - 1);
        }
    }

    pub fn forget(&mut self, address: SocketAddr) {
        self.all.remove(&address);
    }

    /// Never connects to an address again.
    pub fn ban(&mut self, address: IpAddr) {
        if self.banned.len() < MOST_BANNED {
            self.banned.insert(address);
        }
        self.all.retain(|contact, _| contact.ip() != address);
    }

    pub fn is_banned(&self, address: IpAddr) -> bool {
        self.banned.contains(&address)
    }

    /// Removes the addresses that private torrents cannot use.
    pub fn keep_private(&mut self) {
        self.all.retain(|_, contact| contact.source <= Source::Itself);
    }

    /// Ends the pauses after failures.
    pub fn hurry(&mut self) {
        self.all.values_mut().for_each(|contact| {
            (contact.next, contact.failures) = (Duration::ZERO, 0);
        });
    }

    /// Lets each address be used at once, after a pause of the torrent.
    pub fn reset(&mut self) {
        self.all.values_mut().for_each(|contact| {
            (contact.next, contact.failures, contact.is_connected) = (Duration::ZERO, 0, false);
        });
    }
}

/// The key and the state of a peer.
pub type Peers = BTreeMap<Key, Peer>;

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: Filter = Filter { is_local_allowed: true };

    fn address(number: usize) -> SocketAddr {
        let [_, _, high, low] = u32::try_from(number).unwrap().to_be_bytes();
        SocketAddr::from(([10, 0, high, low], 6881))
    }

    #[test]
    fn the_pieces_before_the_metadata_are_checked_later() {
        let read = |messages: &[Message], count| {
            let mut early = Early::default();
            assert!(messages.iter().all(|message| early.note(message)));
            early.read(count).map(|bits| bits.iter().collect::<Vec<_>>())
        };
        let bits = Message::Bitfield(Bytes::from_static(&[0x80]));
        assert_eq!(read(&[], 3), Some(vec![]));
        assert_eq!(read(&[bits.clone(), Message::Have(2)], 3), Some(vec![0, 2]));
        assert_eq!(read(&[bits.clone(), Message::HaveAll], 3), Some(vec![0, 1, 2]));
        assert_eq!(read(&[bits], 9), None);
        assert_eq!(read(&[Message::Have(3)], 3), None);
        let mut early = Early::default();
        assert!((0..20_000).any(|piece| !early.note(&Message::Have(piece))));
    }

    #[test]
    fn a_failed_address_waits_longer_each_time() {
        let (mut contacts, mut random) = (Contacts::default(), fastrand::Rng::with_seed(1));
        contacts.add(address(1), Source::Table, LOCAL);
        contacts.add(address(2), Source::Tracker, LOCAL);
        let at = Duration::from_secs;
        assert_eq!(contacts.next(at(0), &mut random), Some(address(2)));
        assert_eq!(contacts.next(at(0), &mut random), Some(address(1)));
        assert_eq!(contacts.next(at(0), &mut random), None);
        contacts.close(address(1), false, at(0));
        assert_eq!(contacts.next(at(29), &mut random), None);
        assert_eq!(contacts.next(at(30), &mut random), Some(address(1)));
        contacts.close(address(1), false, at(30));
        assert_eq!(contacts.next(at(89), &mut random), None);
        assert_eq!(contacts.next(at(90), &mut random), Some(address(1)));
    }

    #[test]
    fn many_addresses_do_not_replace_the_ones_of_a_tracker() {
        let mut contacts = Contacts::default();
        (0..500).for_each(|number| contacts.add(address(number), Source::Tracker, LOCAL));
        (500..5000).for_each(|number| contacts.add(address(number), Source::Peer, LOCAL));
        assert_eq!(contacts.len(), MOST_CONTACTS);
        assert!((0..500).all(|number| contacts.all.contains_key(&address(number))));
        contacts.keep_private();
        assert_eq!(contacts.len(), 500);
    }

    #[test]
    fn a_banned_or_local_address_is_not_used() {
        let mut contacts = Contacts::default();
        contacts.add(address(1), Source::Tracker, LOCAL);
        contacts.ban(address(1).ip());
        contacts.add(address(1), Source::Tracker, LOCAL);
        contacts.add(address(2), Source::Tracker, Filter::default());
        contacts.add("[::ffff:127.0.0.1]:80".parse().unwrap(), Source::Peer, Filter::default());
        assert_eq!(contacts.len(), 0);
    }
}
