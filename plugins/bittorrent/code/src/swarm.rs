//! The messages between a torrent and its peers.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::time::Duration;

use bytes::{Bytes, BytesMut};

use crate::bits::Bits;
use crate::hash::{BLOCK, InfoHash};
use crate::metainfo::{Info, LARGEST_INFO, too_large};
use crate::peer::{Fetch, Peer, Source, Stage};
use crate::picker::{Arrival, Key, Sender};
use crate::shared::{Action, Link, Report, Shared};
use crate::torrent::{Phase, Torrent};
use crate::wire::{
    Block, Broken, Handshake, Hello, LARGEST_BLOCK, METADATA_PART, Message, Metadata, Numbers,
    Peers,
};

/// The time for a connection, and for the first message.
const CONNECT: Duration = Duration::from_secs(15);
const GREET: Duration = Duration::from_secs(20);
/// The time without a message after which a connection ends, and after which this client sends an empty
/// message.
const SILENCE: Duration = Duration::from_secs(150);
const KEEP_ALIVE: Duration = Duration::from_secs(100);
/// The time that a peer has for a block, and for the whole metadata.
const DELIVER: Duration = Duration::from_mins(1);
/// The pause of a peer without a useful block, and of one that has refused a request.
const REST: Duration = Duration::from_millis(500);
const REFUSED: Duration = Duration::from_secs(2);
/// The number of peers that get blocks at the same time, with the one that gets a chance.
const SLOTS: usize = 8;
/// The speed in bytes for each second that a peer needs for a slot.
const SLOT_SPEED: u64 = 8 * 1024;
/// The time between two choices of the peers that get blocks, and of the one that gets a chance.
const CHOOSE: Duration = Duration::from_secs(10);
const CHANCE: Duration = Duration::from_secs(30);
/// The number of requests that this client keeps for a peer.
const MOST_REQUESTS: usize = 500;
/// The limits for bytes that wait for the connection of a peer.
const LEAST_UNSENT: u64 = 64 * 1024;
const MOST_UNSENT: u64 = 2 * 1024 * 1024;
const TOO_MUCH_UNSENT: u64 = 3 * 1024 * 1024;
/// The number of peers that send the metadata at the same time, and the number of parts on their way.
const MOST_FETCHES: usize = 3;
const MOST_PARTS: u32 = 8;
/// The number of times that a peer can get the whole metadata.
const METADATA_COPIES: u32 = 2;
/// The time between two lists of peers, and the number of peers in one.
const LIST: Duration = Duration::from_mins(1);
const MOST_LISTED: usize = 50;
/// The name of this client for its peers.
const NAME: &str = "text-editor";

impl Torrent {
    /// Opens a connection to an address.
    pub fn add_link(&mut self, address: SocketAddr, shared: &mut Shared) {
        let key = shared.number();
        shared.links.insert(key, Link { hash: Some(self.hash), is_open: false });
        self.peers.insert(key, Peer::new(address, false, shared.now));
        shared.act(Action::Connect { key, address });
    }

    /// Adds a peer that has opened a connection. `handshake` is its first message.
    pub fn accept(
        &mut self,
        key: Key,
        address: SocketAddr,
        handshake: Handshake,
        rest: BytesMut,
        shared: &mut Shared,
    ) {
        let is_welcome = matches!(self.phase, Phase::Running)
            && self.peers.len() < shared.settings.connections_each
            && !self.contacts.is_banned(address.ip().to_canonical());
        if !is_welcome {
            shared.links.remove(&key);
            shared.act(Action::Close { key });
            return;
        }
        let mut peer = Peer::new(address, true, shared.now);
        peer.buffer = rest;
        self.peers.insert(key, peer);
        self.greet(key, handshake, shared);
        self.receive(key, &[], shared);
    }

    pub fn connected(&mut self, key: Key, shared: &mut Shared) {
        if let Some(peer) = self.peers.get_mut(&key) {
            (peer.stage, peer.since, peer.heard) = (Stage::Greeting, shared.now, shared.now);
            let bytes = own_handshake(self.hash, self.own, shared.settings.has_table).write();
            shared.send_bytes(key, peer, bytes);
        }
    }

    /// Ends a connection.
    pub fn drop_peer(&mut self, key: Key, was_useful: bool, shared: &mut Shared) {
        if self.peers.contains_key(&key) {
            shared.act(Action::Close { key });
            self.lose_peer(key, was_useful, shared);
        }
    }

    /// Forgets a peer whose connection has ended.
    pub fn lose_peer(&mut self, key: Key, was_useful: bool, shared: &mut Shared) {
        shared.links.remove(&key);
        let Some(peer) = self.peers.remove(&key) else { return };
        if let Some(picker) = &mut self.picker {
            if let Some(bits) = &peer.bits {
                picker.leave(bits);
            }
            picker.release(peer.asked.iter().map(|(block, _)| *block));
            picker.abandon(key);
        }
        let contact = peer.contact();
        let is_twin = self.peers.values().any(|other| other.contact() == contact);
        if let Some(contact) = contact.filter(|_| !is_twin) {
            self.contacts.close(contact, was_useful, shared.now);
        }
        if self.chance == Some(key) {
            self.chance = None;
        }
    }

    fn ban(&mut self, address: std::net::IpAddr, shared: &mut Shared) {
        let address = address.to_canonical();
        self.contacts.ban(address);
        let peers =
            self.peers.iter().filter(|(_, peer)| peer.address.ip().to_canonical() == address);
        for key in peers.map(|(key, _)| *key).collect::<Vec<_>>() {
            self.drop_peer(key, false, shared);
        }
    }

    /// Uses bytes from a peer.
    pub fn receive(&mut self, key: Key, bytes: &[u8], shared: &mut Shared) {
        let longest = self
            .info
            .as_ref()
            .map_or(LARGEST_INFO / 20 / 8, |info| info.layout.count().div_ceil(8));
        if let Some(peer) = self.peers.get_mut(&key) {
            peer.buffer.extend_from_slice(bytes);
            peer.heard = shared.now;
        }
        while let Some(peer) = self.peers.get_mut(&key) {
            let result = if peer.stage == Stage::Ready {
                let message = Message::take(&mut peer.buffer, longest);
                message.map(|message| message.map(|message| self.hear(key, message, shared)))
            } else {
                let handshake = Handshake::take(&mut peer.buffer);
                handshake.map(|handshake| {
                    handshake.map(|handshake| {
                        self.greet(key, handshake, shared);
                        Ok(())
                    })
                })
            };
            match result {
                Ok(Some(Ok(()))) if self.is_behind(key) => {
                    return self.drop_peer(key, false, shared);
                }
                Ok(Some(Ok(()))) => {}
                Ok(None) => break,
                Ok(Some(Err(Broken))) | Err(Broken) => return self.drop_peer(key, false, shared),
            }
        }
        self.fill(key, shared);
    }

    /// Whether a peer does not read what this client sends.
    fn is_behind(&self, key: Key) -> bool {
        self.peers.get(&key).is_some_and(|peer| peer.unsent > TOO_MUCH_UNSENT)
    }

    /// Uses the first message of a peer, and answers with what this client has.
    fn greet(&mut self, key: Key, handshake: Handshake, shared: &mut Shared) {
        let Some(peer) = self.peers.get_mut(&key) else { return };
        if handshake.id == self.own {
            // The client has found its own address. The other side of the connection learns it from the
            // answer.
            let contact = peer.contact();
            if peer.is_incoming {
                let bytes = own_handshake(self.hash, self.own, false).write();
                shared.send_bytes(key, peer, bytes);
            }
            self.drop_peer(key, false, shared);
            if let Some(contact) = contact {
                self.contacts.forget(contact);
            }
            return;
        }
        if handshake.hash != self.hash {
            return self.drop_peer(key, false, shared);
        }
        (peer.id, peer.is_fast) = (handshake.id, handshake.is_fast);
        let is_incoming = peer.is_incoming;
        let mut others = self.peers.iter().filter(|(other, _)| **other != key);
        let twin = others.find(|(_, peer)| peer.stage == Stage::Ready && peer.id == handshake.id);
        if let Some((twin, other)) = twin.map(|(key, peer)| (*key, peer.is_incoming)) {
            // Both sides keep the connection of the one with the lower ID.
            let keeps_new = other != is_incoming && is_incoming == (handshake.id < self.own);
            self.drop_peer(if keeps_new { twin } else { key }, true, shared);
        }
        let Some(peer) = self.peers.get_mut(&key) else { return };
        (peer.stage, peer.since) = (Stage::Ready, shared.now);
        if is_incoming {
            let bytes = own_handshake(self.hash, self.own, shared.settings.has_table).write();
            shared.send_bytes(key, peer, bytes);
        }
        if handshake.has_extensions {
            let is_private = self.info.as_ref().is_some_and(|info| info.is_private);
            let size = self.info.as_ref().and_then(|info| u32::try_from(info.raw().len()).ok());
            let hello = Message::Hello(Hello {
                numbers: Numbers { peers: u8::from(!is_private), metadata: 1 },
                metadata_size: size,
                port: Some(shared.port),
                requests: u32::try_from(MOST_REQUESTS).ok(),
                client: Some(NAME.into()),
                seen_as: Some(peer.address.ip().to_canonical()),
            });
            shared.send(key, peer, &hello);
        }
        if handshake.has_table && shared.settings.has_table && !self.is_private() {
            let Some(peer) = self.peers.get_mut(&key) else { return };
            shared.send(key, peer, &Message::Port(shared.port));
        }
        if matches!(self.phase, Phase::Running) {
            self.introduce(key, shared);
        }
    }

    /// Sends a peer the list of the pieces that are here, and reads the list of the peer.
    pub fn introduce(&mut self, key: Key, shared: &mut Shared) {
        let Some(peer) = self.peers.get_mut(&key).filter(|peer| peer.stage == Stage::Ready) else {
            return;
        };
        let was_introduced = std::mem::replace(&mut peer.is_introduced, true);
        let Some(picker) = &mut self.picker else {
            if peer.is_fast && !was_introduced {
                shared.send(key, peer, &Message::HaveNone);
            }
            return;
        };
        let offered = picker.offered();
        if was_introduced {
            // The files were already there, but the peer has learned that this client has nothing.
            let mut bytes = BytesMut::new();
            for piece in offered.iter() {
                bytes.extend_from_slice(&Message::Have(piece).write(peer.numbers));
            }
            shared.send_bytes(key, peer, bytes.freeze());
        } else if peer.is_fast && offered.is_full() {
            shared.send(key, peer, &Message::HaveAll);
        } else if offered.set() > 0 {
            let bits = Bytes::copy_from_slice(offered.bytes());
            shared.send(key, peer, &Message::Bitfield(bits));
        } else if peer.is_fast {
            shared.send(key, peer, &Message::HaveNone);
        }
        let Some(bits) = std::mem::take(&mut peer.early).read(offered.count()) else {
            return self.drop_peer(key, false, shared);
        };
        picker.join(&bits);
        peer.bits = Some(bits);
        self.look(key, shared);
    }

    /// Sends a peer whether it has something useful, and ends useless connections.
    pub fn look(&mut self, key: Key, shared: &mut Shared) {
        let (Some(peer), Some(picker)) = (self.peers.get_mut(&key), &self.picker) else { return };
        let Some(bits) = &peer.bits else { return };
        if picker.is_complete() && bits.is_full() {
            return self.drop_peer(key, true, shared);
        }
        let is_wanted = picker.is_useful(bits);
        if is_wanted != peer.is_wanted {
            peer.is_wanted = is_wanted;
            let message = if is_wanted { Message::Interested } else { Message::NotInterested };
            shared.send(key, peer, &message);
        }
    }

    fn hear(&mut self, key: Key, message: Message, shared: &mut Shared) -> Result<(), Broken> {
        let Some(peer) = self.peers.get_mut(&key) else { return Ok(()) };
        match message {
            Message::KeepAlive | Message::Other => {}
            Message::Choke => {
                peer.refuses = true;
                // A peer with the fast extension rejects each request by itself.
                if !peer.is_fast {
                    peer.late = peer.asked.len();
                    let asked = std::mem::take(&mut peer.asked);
                    if let Some(picker) = &mut self.picker {
                        picker.release(asked.into_iter().map(|(block, _)| block));
                        picker.abandon(key);
                    }
                }
            }
            Message::Unchoke => {
                // The time for the blocks continues, so that a peer cannot keep them with this message.
                (peer.refuses, peer.rests) = (false, shared.now);
            }
            Message::Interested => {
                peer.is_interested = true;
                let used = self.peers.values().filter(|peer| !peer.is_refused).count();
                if used < slots(shared) {
                    self.allow(key, true, shared);
                }
            }
            Message::NotInterested => {
                peer.is_interested = false;
                self.allow(key, false, shared);
            }
            Message::Have(_) | Message::Bitfield(_) | Message::HaveAll | Message::HaveNone => {
                return self.hear_pieces(key, &message, shared);
            }
            Message::Request(block) => self.hear_request(key, block, shared)?,
            Message::Cancel(block) => peer.queue.retain(|waiting| *waiting != block),
            Message::Reject(block) => {
                if let Some(place) = peer.asked.iter().position(|(asked, _)| *asked == block) {
                    peer.asked.swap_remove(place);
                    peer.rests = shared.now + REFUSED;
                    if let Some(picker) = &mut self.picker {
                        picker.release([block]);
                        picker.abandon(key);
                    }
                }
            }
            Message::Piece { piece, begin, content } => {
                let length = u32::try_from(content.len()).map_err(|_| Broken)?;
                self.hear_block(key, Block { piece, begin, length }, &content, shared)?;
            }
            Message::Port(port) => {
                let node = SocketAddr::new(peer.address.ip().to_canonical(), port);
                if !self.is_private() && shared.filter.allows(node) {
                    shared.nodes.push(node);
                }
            }
            Message::Hello(hello) => {
                // A peer can change the numbers later, but nothing else.
                peer.numbers = hello.numbers;
                if !std::mem::replace(&mut peer.has_said_hello, true) {
                    self.hear_hello(key, hello, shared);
                }
            }
            Message::Metadata(message) => self.hear_metadata(key, message, shared),
            Message::Peers(peers) => {
                let is_early = peer.listed.is_some_and(|last| shared.now < last + LIST / 2);
                if !is_early {
                    peer.listed = Some(shared.now);
                    let added: Vec<_> = peers.added.into_iter().take(MOST_LISTED).collect();
                    self.add_peers(&added, Source::Peer, shared);
                }
            }
        }
        Ok(())
    }

    fn hear_hello(&mut self, key: Key, hello: Hello, shared: &mut Shared) {
        let Some(peer) = self.peers.get_mut(&key) else { return };
        peer.client = hello.client;
        if peer.is_incoming {
            peer.port = hello.port;
            if let Some(contact) = peer.contact() {
                self.contacts.add(contact, Source::Itself, shared.filter);
                self.contacts.connect(contact);
            }
        }
        if let Some(most) = hello.requests {
            peer.most_requests = usize::try_from(most).unwrap_or(1).max(1);
        }
        let size = hello.metadata_size.filter(|size| *size <= LARGEST_INFO);
        if let Some(size) = hello.metadata_size.filter(|size| *size > LARGEST_INFO) {
            self.obstacle = Some(too_large(size.into()));
        }
        peer.lacks_metadata = size.is_none() || hello.numbers.metadata == 0;
        if let Some(size) = size {
            let fetch = Fetch { size, content: BytesMut::new(), asked: 0, since: shared.now };
            peer.fetch = self.info.is_none().then_some(fetch);
        }
        self.fetch(shared);
    }

    fn hear_pieces(
        &mut self,
        key: Key,
        message: &Message,
        shared: &mut Shared,
    ) -> Result<(), Broken> {
        let Some(peer) = self.peers.get_mut(&key) else { return Ok(()) };
        let (Some(bits), Some(picker)) = (&mut peer.bits, &mut self.picker) else {
            return if peer.early.note(message) { Ok(()) } else { Err(Broken) };
        };
        if let Message::Have(piece) = message {
            if *piece >= bits.count() {
                return Err(Broken);
            }
            if bits.insert(*piece) {
                picker.grow(*piece, bits);
                if picker.wants(*piece) {
                    peer.rests = shared.now;
                }
            }
        } else {
            let count = bits.count();
            let new = match message {
                Message::HaveAll => Bits::full(count),
                Message::Bitfield(bits) => Bits::read(bits, count).ok_or(Broken)?,
                _ => Bits::new(count),
            };
            // This message can only be the first one about pieces.
            if bits.set() > 0 {
                return Err(Broken);
            }
            picker.join(&new);
            *bits = new;
        }
        self.look(key, shared);
        Ok(())
    }

    fn hear_block(
        &mut self,
        key: Key,
        block: Block,
        content: &Bytes,
        shared: &mut Shared,
    ) -> Result<(), Broken> {
        let Some(peer) = self.peers.get_mut(&key) else { return Ok(()) };
        if let Some(place) = peer.asked.iter().position(|(asked, _)| *asked == block) {
            peer.asked.remove(place);
        } else {
            // The block can be one that the client did not want anymore while it was on its way.
            peer.late = peer.late.checked_sub(1).ok_or(Broken)?;
        }
        let size = u64::from(block.length);
        peer.received += size;
        peer.down.add(size, shared.now);
        (peer.delivered, peer.is_slow) = (shared.now, false);
        self.downloaded += size;
        self.down.add(size, shared.now);
        let from = peer.address.ip().to_canonical();
        let (Some(info), Some(picker)) = (&self.info, &mut self.picker) else { return Ok(()) };
        let copies = picker.copies(block);
        match picker.receive(block, content, from, info.piece_hash(block.piece)) {
            Arrival::Useless => self.wasted += size,
            Arrival::More => {}
            Arrival::Correct { content, liars } => {
                self.write(block.piece, &content, shared);
                for liar in liars {
                    self.ban(liar, shared);
                }
            }
            Arrival::Wrong { liar } => {
                self.wasted += u64::from(info.layout.piece_size(block.piece));
                if let Some(liar) = liar {
                    self.ban(liar, shared);
                }
            }
        }
        if copies > 1 {
            for (other, peer) in &mut self.peers {
                if let Some(place) = peer.asked.iter().position(|(asked, _)| *asked == block) {
                    peer.asked.remove(place);
                    peer.late += 1;
                    shared.send(*other, peer, &Message::Cancel(block));
                }
            }
        }
        Ok(())
    }

    /// Asks a peer for more blocks.
    pub fn fill(&mut self, key: Key, shared: &mut Shared) {
        let (Some(info), Some(picker)) = (&self.info, &mut self.picker) else { return };
        let Some(peer) = self.peers.get_mut(&key) else { return };
        let Some(bits) = &peer.bits else { return };
        let is_ready = matches!(self.phase, Phase::Running) && !peer.refuses && peer.is_wanted;
        let target = peer.target(shared.now);
        if !is_ready || peer.rests > shared.now || peer.asked.len() + target / 4 > target {
            return;
        }
        let mut requests = BytesMut::new();
        while peer.asked.len() < target {
            if !shared.down.is_open(shared.now) {
                shared.waits_down = true;
                break;
            }
            let count = if shared.down.limit().is_some() { 1 } else { target - peer.asked.len() };
            let sender = Sender { key, bits, asked: &peer.asked };
            let describe = |piece| Some((info.piece_hash(piece)?, info.layout.piece_size(piece)));
            let blocks = picker.pick(sender, count, shared.now, &mut shared.random, describe);
            if blocks.is_empty() {
                peer.rests = shared.now + REST;
                break;
            }
            if peer.asked.is_empty() {
                peer.delivered = shared.now;
            }
            for block in blocks {
                shared.down.take(block.length.into(), shared.now);
                requests.extend_from_slice(&Message::Request(block).write(peer.numbers));
                peer.asked.push((block, shared.now));
            }
        }
        if !requests.is_empty() {
            shared.send_bytes(key, peer, requests.freeze());
        }
    }

    pub fn fill_all(&mut self, shared: &mut Shared) {
        let mut keys: Vec<_> = self.peers.keys().copied().collect();
        // With a limit the first ones would take all of it.
        if shared.down.limit().is_some() {
            shared.random.shuffle(&mut keys);
        }
        for key in keys {
            self.fill(key, shared);
        }
    }

    fn hear_request(&mut self, key: Key, block: Block, shared: &mut Shared) -> Result<(), Broken> {
        let Some(peer) = self.peers.get_mut(&key) else { return Ok(()) };
        let (Some(info), Some(picker)) = (&self.info, &self.picker) else { return Ok(()) };
        let size = info.layout.piece_size(block.piece);
        let is_inside = block.begin.checked_add(block.length).is_some_and(|end| end <= size);
        if !is_inside || block.length == 0 || block.length > LARGEST_BLOCK {
            return Err(Broken);
        }
        if peer.is_refused || !picker.offers(block.piece) || peer.queue.len() >= MOST_REQUESTS {
            if peer.is_fast {
                shared.send(key, peer, &Message::Reject(block));
            }
            return Ok(());
        }
        peer.queue.push_back(block);
        self.serve(key, shared);
        Ok(())
    }

    /// Sends a peer the blocks that it waits for.
    pub fn serve(&mut self, key: Key, shared: &mut Shared) {
        let (Some(peer), Some(info)) = (self.peers.get_mut(&key), &self.info) else { return };
        let window = window(peer, shared.now);
        while let Some(block) = peer.queue.front().copied() {
            if peer.unsent >= window {
                return;
            }
            if !shared.up.is_open(shared.now) {
                shared.waits_up = true;
                return;
            }
            let Some(content) = shared.cache.get(self.hash, block) else { break };
            peer.queue.pop_front();
            let size = u64::from(block.length);
            shared.up.take(size, shared.now);
            peer.sent += size;
            peer.up.add(size, shared.now);
            self.uploaded += size;
            self.up.add(size, shared.now);
            self.is_changed = true;
            let Block { piece, begin, .. } = block;
            shared.send(key, peer, &Message::Piece { piece, begin, content });
        }
        // The next blocks are often in the same part.
        let next = usize::try_from(window / u64::from(BLOCK)).unwrap_or(1);
        for block in peer.queue.iter().take(next) {
            for (piece, begin) in shared.cache.missing(self.hash, *block) {
                let size = info.layout.piece_size(piece);
                let length = crate::upload::CHUNK.min(size - begin);
                let parts = info.layout.parts(piece, begin, length);
                shared.act(Action::Read { hash: self.hash, piece, begin, parts });
            }
        }
    }

    pub fn serve_all(&mut self, shared: &mut Shared) {
        let mut keys: Vec<_> = self.peers.keys().copied().collect();
        if shared.up.limit().is_some() {
            shared.random.shuffle(&mut keys);
        }
        for key in keys {
            self.serve(key, shared);
        }
    }

    /// Allows the requests of a peer, or refuses them.
    fn allow(&mut self, key: Key, is_allowed: bool, shared: &mut Shared) {
        let Some(peer) = self.peers.get_mut(&key) else { return };
        if peer.is_refused != is_allowed {
            return;
        }
        peer.is_refused = !is_allowed;
        let message = if is_allowed { Message::Unchoke } else { Message::Choke };
        shared.send(key, peer, &message);
        for block in std::mem::take(&mut peer.queue) {
            if peer.is_fast {
                shared.send(key, peer, &Message::Reject(block));
            }
        }
    }

    /// Chooses the peers that get blocks. The ones that send the most are first, or the ones that
    /// receive the most after the download is complete. One more peer gets a chance.
    fn choose(&mut self, shared: &mut Shared) {
        let (now, is_complete) = (shared.now, self.is_complete());
        let mut peers: Vec<_> = self
            .peers
            .iter()
            .filter(|(_, peer)| peer.is_interested && peer.stage == Stage::Ready)
            .map(|(key, peer)| {
                let rate = if is_complete { peer.up.get(now) } else { peer.down.get(now) };
                (rate, shared.random.u32(..), *key)
            })
            .collect();
        peers.sort_unstable_by(|left, right| right.cmp(left));
        let count = slots(shared).saturating_sub(1).max(1);
        let mut chosen: BTreeSet<Key> = peers.iter().take(count).map(|peer| peer.2).collect();
        let others: Vec<_> = peers.iter().skip(count).map(|peer| peer.2).collect();
        let is_waiting = self.chance.is_some_and(|key| others.contains(&key));
        if !is_waiting || self.next_chance <= now {
            self.chance = shared.random.choice(&others).copied();
            self.next_chance = now + CHANCE;
        }
        chosen.extend(self.chance);
        for key in self.peers.keys().copied().collect::<Vec<_>>() {
            self.allow(key, chosen.contains(&key), shared);
        }
    }

    /// Asks peers for the metadata of a magnet link. Each one sends all of it, so that a wrong one
    /// is found.
    fn fetch(&mut self, shared: &mut Shared) {
        if self.info.is_some() {
            return;
        }
        let mut used = 0;
        for (key, peer) in &mut self.peers {
            let Some(fetch) = &mut peer.fetch else { continue };
            used += 1;
            if used > MOST_FETCHES {
                return;
            }
            if fetch.asked == 0 {
                fetch.since = shared.now;
            }
            let count = fetch.size.div_ceil(METADATA_PART);
            let here = u32::try_from(fetch.content.len()).unwrap_or(0) / METADATA_PART;
            let parts = fetch.asked..count.min(here + MOST_PARTS);
            fetch.asked = fetch.asked.max(parts.end);
            for part in parts {
                shared.send(*key, peer, &Message::Metadata(Metadata::Request(part)));
            }
        }
    }

    fn hear_metadata(&mut self, key: Key, message: Metadata, shared: &mut Shared) {
        let Some(peer) = self.peers.get_mut(&key) else { return };
        match message {
            Metadata::Request(part) => {
                let raw = self.info.as_ref().map(Info::raw);
                let start = (part as usize).saturating_mul(METADATA_PART as usize);
                let raw = raw.filter(|raw| start < raw.len() && peer.numbers.metadata != 0);
                let size = raw.and_then(|raw| u32::try_from(raw.len()).ok()).unwrap_or(0);
                let most = size.div_ceil(METADATA_PART) * METADATA_COPIES;
                let is_open = peer.metadata_sent < most && peer.unsent < window(peer, shared.now);
                let message = match raw.filter(|_| is_open) {
                    Some(raw) => {
                        peer.metadata_sent += 1;
                        let end = (start + METADATA_PART as usize).min(raw.len());
                        Metadata::Part { part, size, content: raw.slice(start..end) }
                    }
                    None => Metadata::Reject(part),
                };
                shared.send(key, peer, &Message::Metadata(message));
            }
            Metadata::Part { part, content, .. } => {
                let Some(fetch) = &mut peer.fetch else { return };
                let (start, size) = (fetch.content.len(), fetch.size as usize);
                let length = (size - start).min(METADATA_PART as usize);
                let is_next = part as usize * METADATA_PART as usize == start;
                if !is_next || content.len() != length {
                    return self.end_fetch(key, shared);
                }
                fetch.content.extend_from_slice(&content);
                if fetch.content.len() < size {
                    return self.fetch(shared);
                }
                let raw = fetch.content.split().freeze();
                if InfoHash::v1(&raw) == self.hash {
                    self.learn(raw, shared);
                } else {
                    let address = peer.address.ip();
                    self.ban(address, shared);
                    self.fetch(shared);
                }
            }
            Metadata::Reject(_) => self.end_fetch(key, shared),
        }
    }

    /// Asks another peer for the metadata.
    fn end_fetch(&mut self, key: Key, shared: &mut Shared) {
        if let Some(peer) = self.peers.get_mut(&key) {
            (peer.fetch, peer.lacks_metadata) = (None, true);
        }
        self.fetch(shared);
    }

    /// Uses the metadata from a peer.
    fn learn(&mut self, raw: Bytes, shared: &mut Shared) {
        let info = match Info::read(raw) {
            Ok(info) => info,
            Err(message) => return self.fail(message, shared),
        };
        self.peers.values_mut().for_each(|peer| peer.fetch = None);
        let is_private = info.is_private;
        self.describe(info, shared);
        self.save_info(shared);
        self.obstacle = None;
        shared.report(Report::Described(self.hash));
        if is_private {
            self.contacts.keep_private();
            let is_known = |peer: &Peer| {
                peer.is_incoming || peer.contact().is_some_and(|peer| self.contacts.has(peer))
            };
            let peers = self.peers.iter().filter(|(_, peer)| !is_known(peer));
            for key in peers.map(|(key, _)| *key).collect::<Vec<_>>() {
                self.drop_peer(key, false, shared);
            }
        }
        if std::mem::take(&mut self.waits) {
            self.stop(Phase::Paused, shared);
        } else {
            self.open(shared);
        }
    }

    /// Does what the time requires for each peer.
    pub fn tick_peers(&mut self, shared: &mut Shared) {
        let now = shared.now;
        let is_private = self.is_private();
        let contacts: BTreeSet<_> = self
            .peers
            .values()
            .filter(|peer| peer.stage == Stage::Ready)
            .filter_map(Peer::contact)
            .collect();
        for key in self.peers.keys().copied().collect::<Vec<_>>() {
            let Some(peer) = self.peers.get_mut(&key) else { continue };
            let is_over = match peer.stage {
                Stage::Connecting => now >= peer.since + CONNECT,
                Stage::Greeting => now >= peer.since + GREET,
                Stage::Ready => now >= peer.heard + SILENCE || peer.unsent > TOO_MUCH_UNSENT,
            };
            if is_over {
                let was_useful = peer.received > 0;
                self.drop_peer(key, was_useful, shared);
                continue;
            }
            if peer.stage != Stage::Ready {
                continue;
            }
            if now >= peer.spoke + KEEP_ALIVE {
                shared.send(key, peer, &Message::KeepAlive);
            }
            if !peer.asked.is_empty() && now >= peer.delivered + DELIVER {
                // Others can have these blocks. The peer gets one more request at a time.
                let asked = std::mem::take(&mut peer.asked);
                peer.late += asked.len();
                (peer.is_slow, peer.delivered) = (true, now);
                for (block, _) in &asked {
                    shared.send(key, peer, &Message::Cancel(*block));
                }
                if let Some(picker) = &mut self.picker {
                    picker.release(asked.into_iter().map(|(block, _)| block));
                    picker.abandon(key);
                }
            }
            let is_late = |fetch: &Fetch| fetch.asked > 0 && now >= fetch.since + DELIVER;
            if peer.fetch.as_ref().is_some_and(is_late) {
                self.end_fetch(key, shared);
            }
            self.list(key, &contacts, is_private, shared);
        }
        if self.next_choice <= now {
            self.next_choice = now + CHOOSE;
            self.choose(shared);
        }
        self.fetch(shared);
        self.fill_all(shared);
    }

    /// Sends a peer the addresses of the other peers.
    fn list(
        &mut self,
        key: Key,
        contacts: &BTreeSet<SocketAddr>,
        is_private: bool,
        shared: &mut Shared,
    ) {
        let Some(peer) = self.peers.get_mut(&key) else { return };
        let is_due = peer.told.is_empty() || shared.now >= peer.told_at + LIST;
        if is_private || peer.numbers.peers == 0 || !is_due {
            return;
        }
        let own = peer.contact();
        let new = contacts
            .iter()
            .filter(|contact| Some(**contact) != own && !peer.told.contains(contact));
        let added: Vec<_> = new.copied().take(MOST_LISTED).collect();
        let gone = peer.told.iter().filter(|contact| !contacts.contains(contact));
        let dropped: Vec<_> = gone.copied().take(MOST_LISTED).collect();
        if added.is_empty() && dropped.is_empty() {
            return;
        }
        peer.told_at = shared.now;
        peer.told.extend(&added);
        for contact in &dropped {
            peer.told.remove(contact);
        }
        shared.send(key, peer, &Message::Peers(Peers { added, dropped }));
    }
}

/// Returns the number of bytes that can wait for the connection of a peer.
fn window(peer: &Peer, now: Duration) -> u64 {
    peer.up.get(now).clamp(LEAST_UNSENT, MOST_UNSENT)
}

/// Returns the number of peers that can get blocks at the same time.
fn slots(shared: &Shared) -> usize {
    let for_limit = shared.up.limit().map(|limit| usize::try_from(limit / SLOT_SPEED));
    for_limit.map_or(SLOTS, |count| count.unwrap_or(SLOTS).clamp(2, SLOTS))
}

fn own_handshake(hash: InfoHash, id: [u8; 20], has_table: bool) -> Handshake {
    Handshake { hash, id, has_extensions: true, is_fast: true, has_table }
}
