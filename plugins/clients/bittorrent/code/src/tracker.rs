//! The messages of the trackers, over HTTP and over UDP.

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::time::Duration;

use bytes::{Buf as _, BufMut as _, Bytes, BytesMut};
use frostwire_dht::bencode::{Node, NodeKind, decode_with_limits};
use frostwire_dht::net::Protocol;
use text_editor_interface::text::{cut, plain_name};
use url::Url;

use crate::hash::InfoHash;
use crate::wire::{PeerId, read_peers};

/// The limits for the answer of a tracker.
const DEPTH: usize = 6;
const VALUES: i64 = 20_000;
const MOST_PEERS: usize = 500;
/// The width of a message of a tracker.
const MESSAGE: usize = 120;

const DAMAGED: &str = "The answer of the tracker is damaged";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    Started,
    Regular,
    Completed,
    Stopped,
}

/// The data of this client in a request to a tracker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Announcement {
    pub hash: InfoHash,
    pub id: PeerId,
    pub port: u16,
    pub uploaded: u64,
    pub downloaded: u64,
    pub left: u64,
    pub moment: Moment,
    /// The maximum number of peers in the answer.
    pub wanted: u32,
    /// A number that stays the same if the address of this computer changes.
    pub key: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// The time until the next announcement.
    pub interval: Option<Duration>,
    /// The shortest time until the next announcement.
    pub shortest: Option<Duration>,
    pub peers: Vec<SocketAddr>,
    pub seeds: Option<u32>,
    pub leechers: Option<u32>,
    /// A value that the tracker wants back.
    pub id: Option<Vec<u8>>,
    /// A message for the user. Another person has written it.
    pub warning: Option<String>,
}

fn encode(bytes: &[u8], out: &mut String) {
    for byte in bytes {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(byte) {
            out.push(char::from(*byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
}

impl Announcement {
    /// Returns the address of an HTTP tracker with this announcement.
    pub fn url(&self, tracker: &Url, id: Option<&[u8]>) -> Url {
        let mut query = tracker.query().map_or_default(|query| format!("{query}&"));
        query.push_str("info_hash=");
        encode(&self.hash.0, &mut query);
        query.push_str("&peer_id=");
        encode(&self.id, &mut query);
        let Self { port, uploaded, downloaded, left, wanted, key, .. } = self;
        let _ = write!(
            query,
            "&port={port}&uploaded={uploaded}&downloaded={downloaded}&left={left}\
             &numwant={wanted}&key={key:08x}&compact=1&supportcrypto=0"
        );
        match self.moment {
            Moment::Started => query.push_str("&event=started"),
            Moment::Completed => query.push_str("&event=completed"),
            Moment::Stopped => query.push_str("&event=stopped"),
            Moment::Regular => {}
        }
        if let Some(id) = id {
            query.push_str("&trackerid=");
            encode(id, &mut query);
        }
        let mut url = tracker.clone();
        url.set_query(Some(&query));
        url.set_fragment(None);
        url
    }
}

fn message(bytes: &[u8]) -> String {
    let text: String = String::from_utf8_lossy(bytes).chars().take(1000).collect();
    cut(plain_name(&text).trim(), MESSAGE)
}

/// Returns a number of seconds.
fn seconds(node: &Node<'_>, key: &str) -> Option<Duration> {
    let seconds = node.dict_find_int(key.as_bytes())?.int_value().try_into().ok()?;
    Some(Duration::from_secs(seconds)).filter(|time| !time.is_zero())
}

impl Answer {
    /// Reads the answer of an HTTP tracker, which can be a message about an error.
    pub fn read(body: &[u8]) -> Result<Self, String> {
        let answer = decode_with_limits(body, DEPTH, VALUES).ok();
        let answer = answer.filter(|node| node.kind() == NodeKind::Dict).ok_or(DAMAGED)?;
        if let Some(reason) = answer.dict_find_string(b"failure reason") {
            return Err(message(reason.string_value()));
        }
        let mut peers: Vec<SocketAddr> = Vec::new();
        if let Some(list) = answer.dict_find_list(b"peers") {
            peers.extend(list.list_iter().filter_map(|peer| {
                let address = str::from_utf8(peer.dict_find_string_value(b"ip", b"")).ok()?;
                let port = peer.dict_find_int_value(b"port", 0).try_into().ok()?;
                Some(SocketAddr::new(address.parse().ok()?, port))
            }));
        }
        peers.extend(read_peers(Protocol::V4, answer.dict_find_string_value(b"peers", b"")));
        peers.extend(read_peers(Protocol::V6, answer.dict_find_string_value(b"peers6", b"")));
        peers.truncate(MOST_PEERS);
        let count = |key: &str| answer.dict_find_int(key.as_bytes())?.int_value().try_into().ok();
        let id = answer.dict_find_string(b"tracker id").map(|id| id.string_value().to_vec());
        let warning = answer.dict_find_string(b"warning message");
        Ok(Self {
            interval: seconds(&answer, "interval"),
            shortest: seconds(&answer, "min interval"),
            peers,
            seeds: count("complete"),
            leechers: count("incomplete"),
            id: id.filter(|id| id.len() <= 1000),
            warning: warning.map(|text| message(text.string_value())),
        })
    }
}

/// The start of the messages to a tracker over UDP.
const MAGIC: u64 = 0x417_2710_1980;
/// The time for an answer to the first, the second and the third try.
const WAITS: [Duration; 3] =
    [Duration::from_secs(5), Duration::from_secs(10), Duration::from_secs(20)];
/// The number of addresses of a tracker that the client tries.
const MOST_ADDRESSES: usize = 4;

/// An announcement to a tracker over UDP.
#[derive(Clone, Debug)]
pub struct Exchange {
    announcement: Announcement,
    /// The path in the address of the tracker, which can have a secret of the user.
    path: String,
    addresses: Vec<SocketAddr>,
    /// The number that the tracker repeats.
    number: u32,
    /// The number that the tracker has given to this client.
    connection: Option<u64>,
    tries: usize,
    pub deadline: Duration,
}

/// The meaning of a message for an exchange.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Received {
    /// The message is from somebody else.
    Nothing,
    /// The exchange needs another message, which [`Exchange::send`] returns.
    More,
    Answer(Result<Answer, String>),
}

impl Exchange {
    pub fn new(announcement: Announcement, tracker: &Url, mut addresses: Vec<SocketAddr>) -> Self {
        addresses.truncate(MOST_ADDRESSES);
        let query = tracker.query().map_or_default(|query| format!("?{query}"));
        let path = format!("{}{query}", tracker.path());
        let (number, connection, tries) = (0, None, 0);
        let deadline = Duration::ZERO;
        Self { announcement, path, addresses, number, connection, tries, deadline }
    }

    /// Returns the next message, or `None` if no address of the tracker has answered.
    pub fn send(
        &mut self,
        now: Duration,
        random: &mut fastrand::Rng,
    ) -> Option<(SocketAddr, Bytes)> {
        // The last announcement needs no answer.
        let tries = if self.announcement.moment == Moment::Stopped { 2 } else { WAITS.len() };
        if self.tries == tries {
            self.addresses.remove(0);
            (self.tries, self.connection) = (0, None);
        }
        let address = *self.addresses.first()?;
        self.deadline = now + WAITS[self.tries];
        self.tries += 1;
        self.number = random.u32(..);
        let mut message = BytesMut::new();
        let Some(connection) = self.connection else {
            message.put_u64(MAGIC);
            message.put_u32(0);
            message.put_u32(self.number);
            return Some((address, message.freeze()));
        };
        let own = &self.announcement;
        message.put_u64(connection);
        message.put_u32(1);
        message.put_u32(self.number);
        message.put_slice(&own.hash.0);
        message.put_slice(&own.id);
        message.put_u64(own.downloaded);
        message.put_u64(own.left);
        message.put_u64(own.uploaded);
        message.put_u32(match own.moment {
            Moment::Regular => 0,
            Moment::Completed => 1,
            Moment::Started => 2,
            Moment::Stopped => 3,
        });
        message.put_u32(0);
        message.put_u32(own.key);
        message.put_u32(own.wanted);
        message.put_u16(own.port);
        for part in self.path.as_bytes().chunks(255).filter(|_| self.path != "/") {
            message.put_u8(2);
            message.put_u8(part.len().try_into().unwrap_or(0));
            message.put_slice(part);
        }
        Some((address, message.freeze()))
    }

    pub fn receive(&mut self, from: SocketAddr, mut bytes: &[u8]) -> Received {
        let (Ok(action), Ok(number)) = (bytes.try_get_u32(), bytes.try_get_u32()) else {
            return Received::Nothing;
        };
        if self.addresses.first() != Some(&from) || number != self.number || self.tries == 0 {
            return Received::Nothing;
        }
        match (action, self.connection) {
            (0, None) => {
                self.connection = bytes.try_get_u64().ok();
                self.tries = 0;
                if self.connection.is_some() { Received::More } else { Received::Nothing }
            }
            (1, Some(_)) if bytes.len() >= 12 => {
                let interval = Duration::from_secs(bytes.get_u32().into());
                let (leechers, seeds) = (bytes.get_u32(), bytes.get_u32());
                let protocol = if from.is_ipv4() { Protocol::V4 } else { Protocol::V6 };
                Received::Answer(Ok(Answer {
                    interval: Some(interval).filter(|time| !time.is_zero()),
                    peers: read_peers(protocol, bytes).collect(),
                    seeds: Some(seeds),
                    leechers: Some(leechers),
                    ..Answer::default()
                }))
            }
            (3, _) => Received::Answer(Err(message(bytes))),
            _ => Received::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn announcement() -> Announcement {
        Announcement {
            hash: InfoHash(*b"\x12\x34\x56\x78\x9a\xbc\xde\xf1\x23\x45abcdefghij"),
            id: *b"-tE1000-abcdefghijkl",
            port: 51_413,
            uploaded: 1,
            downloaded: 2,
            left: 3,
            moment: Moment::Started,
            wanted: 50,
            key: 0xabc,
        }
    }

    #[test]
    fn the_address_keeps_the_key_of_the_user() {
        let tracker = Url::parse("http://t.example/ann?passkey=a%26b#x").unwrap();
        let url = announcement().url(&tracker, Some(b"1 2"));
        assert_eq!(
            url.as_str(),
            "http://t.example/ann?passkey=a%26b&info_hash=%124Vx%9A%BC%DE%F1%23Eabcdefghij\
             &peer_id=-tE1000-abcdefghijkl&port=51413&uploaded=1&downloaded=2&left=3&numwant=50\
             &key=00000abc&compact=1&supportcrypto=0&event=started&trackerid=1%202"
        );
    }

    #[test]
    fn an_answer_has_peers_in_each_form() {
        let short = b"d8:completei5e10:incompletei6e8:intervali1800e12:min intervali60e\
            5:peers6:\x01\x02\x03\x04\x00\x506:peers618: \x01\x0d\xb8\0\0\0\0\0\0\0\0\0\0\0\x01\x00\x51\
            10:tracker id1:xe";
        let answer = Answer::read(short).unwrap();
        let peers = ["1.2.3.4:80", "[2001:db8::1]:81"].map(|peer| peer.parse().unwrap());
        assert_eq!(answer.peers, peers);
        assert_eq!((answer.seeds, answer.leechers), (Some(5), Some(6)));
        assert_eq!(answer.interval, Some(Duration::from_mins(30)));
        assert_eq!(answer.id.as_deref(), Some(&b"x"[..]));
        let long = b"d5:peersld2:ip7:1.2.3.44:porti80eed2:ip9:not a one4:porti80eeee";
        assert_eq!(Answer::read(long).unwrap().peers, peers[..1]);
    }

    #[test]
    fn an_answer_can_be_an_error() {
        let error = Answer::read(b"d14:failure reason12:No\nsuch\x1b[31me").unwrap_err();
        assert!(!error.contains(['\n', '\x1b']) && error.starts_with("No"), "{error}");
        for body in [&b""[..], b"<html>", b"le", b"i5e", &b"l".repeat(100_000)] {
            assert_eq!(Answer::read(body).unwrap_err(), DAMAGED);
        }
        let negative = Answer::read(b"d8:completei-5e8:intervali-1ee").unwrap();
        assert_eq!(negative, Answer::default());
    }

    #[test]
    fn a_tracker_over_udp_gets_a_number_first() {
        let mut random = fastrand::Rng::with_seed(1);
        let address: SocketAddr = "192.0.2.1:80".parse().unwrap();
        let tracker = Url::parse("udp://t.example:80/ann?key=1").unwrap();
        let mut exchange = Exchange::new(announcement(), &tracker, vec![address]);
        let (to, first) = exchange.send(Duration::ZERO, &mut random).unwrap();
        assert_eq!((to, first.len()), (address, 16));
        let answer = |action: u32, request: &[u8], rest: &[u8]| {
            [&action.to_be_bytes()[..], &request[12..16], rest].concat()
        };
        let hello = answer(0, &first, &7_u64.to_be_bytes());
        assert_eq!(exchange.receive("192.0.2.2:80".parse().unwrap(), &hello), Received::Nothing);
        assert_eq!(exchange.receive(address, &hello[..12]), Received::Nothing);
        let mut exchange = Exchange::new(announcement(), &tracker, vec![address]);
        let (_, first) = exchange.send(Duration::ZERO, &mut random).unwrap();
        let hello = answer(0, &first, &7_u64.to_be_bytes());
        assert_eq!(exchange.receive(address, &hello), Received::More);
        let (_, second) = exchange.send(Duration::ZERO, &mut random).unwrap();
        assert_eq!(&second[..12], [&7_u64.to_be_bytes()[..], &[0, 0, 0, 1]].concat());
        assert_eq!(&second[98..], b"\x02\x0a/ann?key=1");
        assert_eq!(exchange.receive(address, &hello), Received::Nothing);
        let body = [&[0, 0, 7, 8, 0, 0, 0, 2, 0, 0, 0, 1][..], &[1, 2, 3, 4, 0, 80, 9]].concat();
        let Received::Answer(Ok(found)) = exchange.receive(address, &answer(1, &second, &body))
        else {
            panic!("no answer");
        };
        assert_eq!(found.peers, ["1.2.3.4:80".parse().unwrap()]);
        assert_eq!((found.seeds, found.leechers), (Some(1), Some(2)));
        let error = exchange.receive(address, &answer(3, &second, b"No"));
        assert_eq!(error, Received::Answer(Err("No".into())));
    }

    #[test]
    fn a_silent_tracker_is_asked_at_each_address() {
        let mut random = fastrand::Rng::with_seed(1);
        let addresses = ["192.0.2.1:80", "192.0.2.2:80"].map(|address| address.parse().unwrap());
        let tracker = Url::parse("udp://t.example:80").unwrap();
        let mut exchange = Exchange::new(announcement(), &tracker, addresses.to_vec());
        let (mut now, mut asked) = (Duration::ZERO, Vec::new());
        while let Some((to, _)) = exchange.send(now, &mut random) {
            asked.push(to);
            now = exchange.deadline;
        }
        let expected = addresses.map(|address| [address; 3]).concat();
        assert_eq!((asked, now), (expected, Duration::from_secs(70)));
    }

    proptest! {
        #[test]
        fn no_answer_is_a_panic(bytes: Vec<u8>) {
            let _ = Answer::read(&bytes);
            let _ = Answer::read(&[&b"d5:peers"[..], &bytes].concat());
            let address = "192.0.2.1:80".parse().unwrap();
            let tracker = Url::parse("udp://t.example:80").unwrap();
            let mut exchange = Exchange::new(announcement(), &tracker, vec![address]);
            exchange.connection = Some(1);
            let _ = exchange.send(Duration::ZERO, &mut fastrand::Rng::with_seed(1));
            let start = [&[0, 0, 0, 1][..], &exchange.number.to_be_bytes()].concat();
            let _ = exchange.receive(address, &[start, bytes].concat());
        }
    }
}
