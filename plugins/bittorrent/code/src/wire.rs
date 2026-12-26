//! The messages between two peers.

use std::net::{IpAddr, SocketAddr};

use bytes::{Buf as _, BufMut as _, Bytes, BytesMut};
use frostwire_dht::bencode::{Entry, Node, decode_with_limits};
use frostwire_dht::net::{Protocol, read_endpoint, write_endpoint};

use crate::hash::InfoHash;

const PROTOCOL: &[u8; 20] = b"\x13BitTorrent protocol";
/// The size of the first message in bytes.
pub const HANDSHAKE: usize = 68;
/// The largest block that a peer can request, in bytes.
pub const LARGEST_BLOCK: u32 = 128 * 1024;
/// The size of a part of the metadata in bytes.
pub const METADATA_PART: u32 = 16 * 1024;
/// The limits for a dictionary from a peer.
const DEPTH: usize = 8;
const VALUES: i64 = 2000;
/// The number of peers in one message that the client reads.
const MOST_PEERS: usize = 200;
/// The number of the extension protocol, and the numbers of the extensions of this client.
const EXTENDED: u8 = 20;
const OUR_PEERS: u8 = 1;
const OUR_METADATA: u8 = 2;

/// The ID of a program that takes part in a torrent.
pub type PeerId = [u8; 20];

/// The first message of each side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handshake {
    pub hash: InfoHash,
    pub id: PeerId,
    pub has_extensions: bool,
    /// Whether the peer knows the messages of the fast extension.
    pub is_fast: bool,
    /// Whether the peer takes part in the hash table.
    pub has_table: bool,
}

impl Handshake {
    pub fn write(&self) -> Bytes {
        let mut bytes = BytesMut::with_capacity(HANDSHAKE);
        bytes.put_slice(PROTOCOL);
        let last = u8::from(self.has_table) | u8::from(self.is_fast) << 2;
        bytes.put_slice(&[0, 0, 0, 0, 0, u8::from(self.has_extensions) << 4, 0, last]);
        bytes.put_slice(&self.hash.0);
        bytes.put_slice(&self.id);
        bytes.freeze()
    }

    /// Takes a handshake from the start of the bytes. Returns `None` until it is complete.
    pub fn take(bytes: &mut BytesMut) -> Result<Option<Self>, Broken> {
        let start = bytes.len().min(PROTOCOL.len());
        if bytes[..start] != PROTOCOL[..start] {
            return Err(Broken);
        }
        if bytes.len() < HANDSHAKE {
            return Ok(None);
        }
        let mut message = bytes.split_to(HANDSHAKE);
        message.advance(PROTOCOL.len());
        let mut flags = [0; 8];
        message.copy_to_slice(&mut flags);
        let (mut hash, mut id) = ([0; 20], [0; 20]);
        message.copy_to_slice(&mut hash);
        message.copy_to_slice(&mut id);
        Ok(Some(Self {
            hash: InfoHash(hash),
            id,
            has_extensions: flags[5] & 0x10 != 0,
            is_fast: flags[7] & 4 != 0,
            has_table: flags[7] & 1 != 0,
        }))
    }
}

/// A peer has sent something that is not in the protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broken;

/// A part of a piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Block {
    pub piece: u32,
    pub begin: u32,
    pub length: u32,
}

impl Block {
    fn take(body: &mut Bytes) -> Option<Self> {
        let mut number = || body.try_get_u32().ok();
        Some(Self { piece: number()?, begin: number()?, length: number()? })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    KeepAlive,
    Choke,
    Unchoke,
    Interested,
    NotInterested,
    Have(u32),
    Bitfield(Bytes),
    HaveAll,
    HaveNone,
    Request(Block),
    Cancel(Block),
    Reject(Block),
    Piece {
        piece: u32,
        begin: u32,
        content: Bytes,
    },
    /// The port of the peer in the hash table.
    Port(u16),
    Hello(Hello),
    Metadata(Metadata),
    Peers(Peers),
    /// A message that this client does not need.
    Other,
}

/// The numbers that a peer has given to its extensions. Zero is for one that it does not have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Numbers {
    pub peers: u8,
    pub metadata: u8,
}

/// The first message of the extension protocol.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hello {
    pub numbers: Numbers,
    /// The size of the info dictionary in bytes, if the peer has it.
    pub metadata_size: Option<u32>,
    /// The port where the peer accepts connections.
    pub port: Option<u16>,
    /// The number of requests that the peer keeps.
    pub requests: Option<u32>,
    /// The name of the program. Another person has chosen it.
    pub client: Option<String>,
    /// The address of the receiver, as the sender sees it.
    pub seen_as: Option<IpAddr>,
}

/// A message about the info dictionary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Metadata {
    Request(u32),
    Part { part: u32, size: u32, content: Bytes },
    Reject(u32),
}

/// The changes in the peers of a peer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Peers {
    pub added: Vec<SocketAddr>,
    pub dropped: Vec<SocketAddr>,
}

impl Message {
    /// Writes a message. `numbers` are the ones of the receiver.
    pub fn write(&self, numbers: Numbers) -> Bytes {
        let mut out = BytesMut::new();
        let block = |out: &mut BytesMut, block: &Block| {
            out.put_u32(block.piece);
            out.put_u32(block.begin);
            out.put_u32(block.length);
        };
        out.put_u32(0);
        match self {
            Self::KeepAlive | Self::Other => {}
            Self::Choke => out.put_u8(0),
            Self::Unchoke => out.put_u8(1),
            Self::Interested => out.put_u8(2),
            Self::NotInterested => out.put_u8(3),
            Self::Have(piece) => {
                out.put_u8(4);
                out.put_u32(*piece);
            }
            Self::Bitfield(bits) => {
                out.put_u8(5);
                out.put_slice(bits);
            }
            Self::Request(request) => {
                out.put_u8(6);
                block(&mut out, request);
            }
            Self::Piece { piece, begin, content } => {
                out.reserve(9 + content.len());
                out.put_u8(7);
                out.put_u32(*piece);
                out.put_u32(*begin);
                out.put_slice(content);
            }
            Self::Cancel(request) => {
                out.put_u8(8);
                block(&mut out, request);
            }
            Self::Port(port) => {
                out.put_u8(9);
                out.put_u16(*port);
            }
            Self::HaveAll => out.put_u8(14),
            Self::HaveNone => out.put_u8(15),
            Self::Reject(request) => {
                out.put_u8(16);
                block(&mut out, request);
            }
            Self::Hello(hello) => {
                out.put_slice(&[EXTENDED, 0]);
                out.put_slice(&hello.write());
            }
            Self::Metadata(metadata) => {
                out.put_slice(&[EXTENDED, numbers.metadata]);
                metadata.write(&mut out);
            }
            Self::Peers(peers) => {
                out.put_slice(&[EXTENDED, numbers.peers]);
                out.put_slice(&peers.write());
            }
        }
        // The longest messages are a list of pieces and a block.
        let length = u32::try_from(out.len() - 4).unwrap_or(0);
        out[..4].copy_from_slice(&length.to_be_bytes());
        out.freeze()
    }

    /// Takes a message from the start of the bytes. Returns `None` until it is complete. `longest` is
    /// the longest list of pieces that is possible.
    pub fn take(bytes: &mut BytesMut, longest: u32) -> Result<Option<Self>, Broken> {
        let Some(length) = bytes.first_chunk().map(|length| u32::from_be_bytes(*length)) else {
            return Ok(None);
        };
        if length > (LARGEST_BLOCK + 9).max(longest.saturating_add(1)) {
            return Err(Broken);
        }
        let length = length as usize;
        if bytes.len() < 4 + length {
            bytes.reserve(4 + length - bytes.len());
            return Ok(None);
        }
        bytes.advance(4);
        let body = bytes.split_to(length).freeze();
        Self::read(body).map(Some).ok_or(Broken)
    }

    fn read(mut body: Bytes) -> Option<Self> {
        if body.is_empty() {
            return Some(Self::KeepAlive);
        }
        let number = body.get_u8();
        let message = match number {
            0 => Self::Choke,
            1 => Self::Unchoke,
            2 => Self::Interested,
            3 => Self::NotInterested,
            4 => Self::Have(body.try_get_u32().ok()?),
            5 => Self::Bitfield(body.split_off(0)),
            6 => Self::Request(Block::take(&mut body)?),
            7 => {
                let piece = body.try_get_u32().ok()?;
                Self::Piece { piece, begin: body.try_get_u32().ok()?, content: body.split_off(0) }
            }
            8 => Self::Cancel(Block::take(&mut body)?),
            9 => Self::Port(body.try_get_u16().ok()?),
            14 => Self::HaveAll,
            15 => Self::HaveNone,
            16 => Self::Reject(Block::take(&mut body)?),
            EXTENDED => match body.try_get_u8().ok()? {
                0 => Self::Hello(Hello::read(&body)?),
                OUR_PEERS => Self::Peers(Peers::read(&body)?),
                OUR_METADATA => Metadata::read(&body)?,
                _ => Self::Other,
            },
            _ => Self::Other,
        };
        Some(message)
    }
}

fn decode(bytes: &[u8]) -> Option<Node<'_>> {
    decode_with_limits(bytes, DEPTH, VALUES).ok()
}

fn number<T: TryFrom<i64>>(node: &Node<'_>, key: &str) -> Option<T> {
    node.dict_find_int(key.as_bytes())?.int_value().try_into().ok()
}

impl Hello {
    fn write(&self) -> Vec<u8> {
        let mut numbers = Entry::dict();
        numbers.set("ut_metadata", OUR_METADATA);
        if self.numbers.peers != 0 {
            numbers.set("ut_pex", OUR_PEERS);
        }
        let mut hello = Entry::dict();
        hello.set("m", numbers);
        if let Some(size) = self.metadata_size {
            hello.set("metadata_size", size);
        }
        if let Some(port) = self.port {
            hello.set("p", port);
        }
        if let Some(requests) = self.requests {
            hello.set("reqq", requests);
        }
        if let Some(client) = &self.client {
            hello.set("v", client.as_str());
        }
        if let Some(address) = self.seen_as {
            let bytes = match address {
                IpAddr::V4(address) => address.octets().to_vec(),
                IpAddr::V6(address) => address.octets().to_vec(),
            };
            hello.set("yourip", bytes);
        }
        hello.encode()
    }

    fn read(body: &[u8]) -> Option<Self> {
        let hello = decode(body)?;
        let numbers = hello.dict_find_dict(b"m");
        let extension = |name| numbers.and_then(|numbers| number(numbers, name)).unwrap_or(0);
        let seen_as = hello.dict_find_string_value(b"yourip", b"");
        let v4 = <[u8; 4]>::try_from(seen_as).map(IpAddr::from);
        let client = hello.dict_find_string(b"v").map(|name| {
            let name = String::from_utf8_lossy(name.string_value());
            name.chars().filter(|character| !character.is_control()).take(40).collect()
        });
        Some(Self {
            numbers: Numbers { peers: extension("ut_pex"), metadata: extension("ut_metadata") },
            metadata_size: number(&hello, "metadata_size").filter(|size| *size > 0),
            port: number(&hello, "p").filter(|port| *port > 0),
            requests: number(&hello, "reqq"),
            client,
            seen_as: v4.or_else(|_| <[u8; 16]>::try_from(seen_as).map(IpAddr::from)).ok(),
        })
    }
}

impl Metadata {
    fn write(&self, out: &mut BytesMut) {
        let mut message = Entry::dict();
        let (kind, part) = match self {
            Self::Request(part) => (0, part),
            Self::Part { part, size, .. } => {
                message.set("total_size", *size);
                (1, part)
            }
            Self::Reject(part) => (2, part),
        };
        message.set("msg_type", kind);
        message.set("piece", *part);
        out.put_slice(&message.encode());
        if let Self::Part { content, .. } = self {
            out.put_slice(content);
        }
    }

    fn read(body: &Bytes) -> Option<Message> {
        // The content of the part is after the dictionary.
        let message = decode(body)?;
        let part = number(&message, "piece")?;
        Some(Message::Metadata(match message.dict_find_int_value(b"msg_type", -1) {
            0 => Self::Request(part),
            1 => {
                let content = body.slice(message.data_section().len()..);
                Self::Part { part, size: number(&message, "total_size")?, content }
            }
            2 => Self::Reject(part),
            // This is a message of a later version.
            _ => return Some(Message::Other),
        }))
    }
}

impl Peers {
    fn write(&self) -> Vec<u8> {
        let mut message = Entry::dict();
        for (name, peers) in [("added", &self.added), ("dropped", &self.dropped)] {
            let (mut v4, mut v6, mut flags) = (Vec::new(), Vec::new(), [0, 0]);
            for peer in peers {
                write_endpoint(peer, if peer.is_ipv4() { &mut v4 } else { &mut v6 });
                flags[usize::from(peer.is_ipv6())] += 1;
            }
            message.set(name, v4);
            message.set(format!("{name}6"), v6);
            if name == "added" {
                message.set("added.f", vec![0; flags[0]]);
                message.set("added6.f", vec![0; flags[1]]);
            }
        }
        message.encode()
    }

    fn read(body: &[u8]) -> Option<Self> {
        let message = decode(body)?;
        let list = |name: &str| {
            let v4 = message.dict_find_string_value(name.as_bytes(), b"");
            let v6 = message.dict_find_string_value(format!("{name}6").as_bytes(), b"");
            read_peers(Protocol::V4, v4).chain(read_peers(Protocol::V6, v6)).collect()
        };
        Some(Self { added: list("added"), dropped: list("dropped") })
    }
}

/// Reads a list of addresses in the short form. An incomplete one at the end is ignored.
pub fn read_peers(protocol: Protocol, bytes: &[u8]) -> impl Iterator<Item = SocketAddr> {
    let peers = bytes.chunks_exact(protocol.endpoint_len());
    peers.filter_map(move |peer| read_endpoint(protocol, peer)).take(MOST_PEERS)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::hash::BLOCK;

    const THEIRS: Numbers = Numbers { peers: OUR_PEERS, metadata: OUR_METADATA };

    fn messages() -> Vec<Message> {
        let block = Block { piece: 7, begin: BLOCK, length: 5 };
        let hello = Hello {
            numbers: THEIRS,
            metadata_size: Some(31_235),
            port: Some(51_413),
            requests: Some(250),
            client: Some("text-editor".into()),
            seen_as: Some([192, 0, 2, 1].into()),
        };
        let peers = Peers {
            added: vec!["192.0.2.1:5".parse().unwrap(), "[2001:db8::1]:6".parse().unwrap()],
            dropped: vec!["192.0.2.9:80".parse().unwrap()],
        };
        let content = Bytes::from_static(b"d4:");
        vec![
            Message::KeepAlive,
            Message::Choke,
            Message::Unchoke,
            Message::Interested,
            Message::NotInterested,
            Message::Have(3),
            Message::Bitfield(Bytes::from_static(&[0xf0])),
            Message::HaveAll,
            Message::HaveNone,
            Message::Request(block),
            Message::Cancel(block),
            Message::Reject(block),
            Message::Piece { piece: 7, begin: BLOCK, content: Bytes::from_static(b"hello") },
            Message::Port(6881),
            Message::Hello(hello),
            Message::Metadata(Metadata::Request(1)),
            Message::Metadata(Metadata::Part { part: 1, size: 16_387, content }),
            Message::Metadata(Metadata::Reject(1)),
            Message::Peers(peers),
        ]
    }

    #[test]
    fn each_message_arrives_in_parts() {
        let bytes: Vec<u8> = messages().iter().flat_map(|one| one.write(THEIRS)).collect();
        for size in [1, 3, 1000] {
            let (mut waiting, mut arrived) = (BytesMut::new(), Vec::new());
            for part in bytes.chunks(size) {
                waiting.put_slice(part);
                while let Some(message) = Message::take(&mut waiting, 0).unwrap() {
                    arrived.push(message);
                }
            }
            assert_eq!(arrived, messages(), "{size}");
            assert!(waiting.is_empty());
        }
    }

    #[test]
    fn the_handshake_names_the_extensions() {
        for (has_extensions, is_fast, has_table) in [(true, false, true), (false, true, false)] {
            let hash = InfoHash([5; 20]);
            let own = Handshake { hash, id: [9; 20], has_extensions, is_fast, has_table };
            let mut bytes = BytesMut::from(&own.write()[..HANDSHAKE - 1]);
            assert_eq!(Handshake::take(&mut bytes), Ok(None));
            bytes.put_slice(&[9, 77]);
            assert_eq!(Handshake::take(&mut bytes), Ok(Some(own)));
            assert_eq!(&bytes[..], [77]);
        }
        for wrong in [&b"GET / HTTP/1.1"[..], b"\x13BitTorrent protocoX", b"\x14"] {
            assert_eq!(Handshake::take(&mut BytesMut::from(wrong)), Err(Broken));
        }
    }

    #[test]
    fn a_message_without_an_end_is_refused_at_its_start() {
        let mut bytes = BytesMut::from(&(LARGEST_BLOCK + 10).to_be_bytes()[..]);
        assert_eq!(Message::take(&mut bytes, 0), Err(Broken));
        assert_eq!(Message::take(&mut bytes, LARGEST_BLOCK * 2), Ok(None));
        assert_eq!(Message::take(&mut BytesMut::from(&[0xff; 4][..]), u32::MAX - 9), Err(Broken));
    }

    #[test]
    fn an_unknown_message_is_ignored_and_a_short_one_is_refused() {
        let take = |body: &[u8]| {
            let mut bytes = BytesMut::new();
            bytes.put_u32(body.len().try_into().unwrap());
            bytes.put_slice(body);
            Message::take(&mut bytes, 0)
        };
        for body in [&[13][..], &[99, 1, 2], &[20, 9, 1], b"\x14\x02d8:msg_typei7e5:piecei0ee"] {
            assert_eq!(take(body), Ok(Some(Message::Other)), "{body:?}");
        }
        for body in [&[4, 0][..], &[6, 0, 0, 0, 1], &[7, 0], &[9], &[20], &[20, 0], &[20, 1, 9]] {
            assert_eq!(take(body), Err(Broken), "{body:?}");
        }
    }

    proptest! {
        #[test]
        fn no_bytes_are_a_panic(bytes: Vec<u8>, number in 0_u8..22, extension in 0_u8..4) {
            let mut raw = BytesMut::from(&bytes[..]);
            while let Ok(Some(_)) = Message::take(&mut raw, 100) {}
            let _ = Handshake::take(&mut BytesMut::from(&bytes[..]));
            let _ = Message::read([&[number][..], &bytes].concat().into());
            let _ = Message::read([&[20, extension][..], &bytes].concat().into());
        }
    }
}
