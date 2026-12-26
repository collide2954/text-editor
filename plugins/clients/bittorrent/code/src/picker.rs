//! The order of the pieces and the peers that send them. Rare pieces are first, and each peer has a piece
//! for itself where that is possible, so that the source of a wrong piece is known.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::rc::Rc;
use std::time::Duration;

use bytes::Bytes;
use sha1::{Digest as _, Sha1};

use crate::bits::Bits;
use crate::hash::{BLOCK, Hasher, PieceHash};
use crate::wire::Block;

/// The number of a connection. The client never uses a number twice.
pub type Key = u64;

/// The number of peers that send the same block at the end of a download.
const MOST_COPIES: u8 = 3;
/// The number of pieces that the client takes in any order, so that it soon has something for others.
const FIRST: u32 = 4;
/// The time until the order of the pieces is computed again, and the number of pieces for one more
/// second.
const REST: Duration = Duration::from_secs(1);
const PIECES_FOR_A_SECOND: u32 = 50_000;

/// The maximum number of blocks from wrong pieces in memory for each piece.
const MOST_SUSPECTS: usize = 20_000;

/// The memory for pieces that are not on the disk yet, for all torrents together.
#[derive(Clone, Debug)]
pub struct Budget {
    used: Rc<Cell<u64>>,
    limit: u64,
}

/// A part of the budget, which is free again when this value is dropped.
#[derive(Debug)]
pub struct Share {
    used: Rc<Cell<u64>>,
    size: u64,
}

impl Drop for Share {
    fn drop(&mut self) {
        self.used.set(self.used.get() - self.size);
    }
}

impl Budget {
    pub fn new(limit: u64) -> Self {
        Self { used: Rc::default(), limit }
    }

    pub fn used(&self) -> u64 {
        self.used.get()
    }

    /// Takes a part of the budget. `is_first` is for a torrent without a piece in memory. It gets one
    /// also beyond the limit, so that no torrent waits for all others.
    fn take(&self, size: u32, is_first: bool) -> Option<Share> {
        let used = self.used.get() + u64::from(size);
        let limit = if is_first { self.limit * 4 } else { self.limit };
        if used > limit {
            return None;
        }
        self.used.set(used);
        Some(Share { used: Rc::clone(&self.used), size: size.into() })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Free,
    /// The number of peers that have to send this block.
    Asked(u8),
    Here,
}

/// A piece that is only partly here.
#[derive(Debug)]
struct Active {
    content: Vec<u8>,
    slots: Vec<Slot>,
    /// The peer that sent each block.
    from: Vec<IpAddr>,
    free: usize,
    missing: usize,
    /// The peer that has this piece for itself.
    owner: Option<Key>,
    /// Whether no other peer can help, because a wrong block was in the piece.
    is_alone: bool,
    hasher: Hasher,
    hashed: usize,
    share: Share,
}

impl Active {
    fn block(&self, piece: u32, index: usize) -> Block {
        let begin = index * BLOCK as usize;
        let length = (self.content.len() - begin).min(BLOCK as usize);
        let number = |value: usize| u32::try_from(value).unwrap_or(0);
        Block { piece, begin: number(begin), length: number(length) }
    }

    /// Adds the blocks at the start to the hash that are not in it yet.
    fn hash(&mut self) {
        let block = BLOCK as usize;
        let end = self.slots[self.hashed..].iter().position(|slot| *slot != Slot::Here);
        let end = end.map_or(self.slots.len(), |count| self.hashed + count);
        let range = (self.hashed * block)..(end * block).min(self.content.len());
        if !range.is_empty() {
            self.hasher.update(&self.content[range]);
            self.hashed = end;
        }
    }
}

/// The result of a block.
#[derive(Debug)]
pub enum Arrival {
    /// The client has the block already, or does not want it.
    Useless,
    More,
    /// The piece is complete and correct.
    Correct {
        content: Bytes,
        liars: Vec<IpAddr>,
    },
    /// The piece is wrong. `liar` is the peer that has sent all of it.
    Wrong {
        liar: Option<IpAddr>,
    },
}

/// Blocks of a wrong piece, with the peers that sent them and the hashes of the content.
type Suspects = Vec<(usize, IpAddr, [u8; 20])>;

#[derive(Debug)]
pub struct Picker {
    /// The pieces that are complete.
    have: Bits,
    /// The pieces in `have` that others cannot get, because a part is in a file that is not selected.
    partial: Bits,
    wanted: Bits,
    /// The number of peers with each piece, without the peers that have all.
    peers: Vec<u32>,
    active: BTreeMap<u32, Active>,
    /// The pieces that are complete and on the way to the disk.
    writing: BTreeMap<u32, Share>,
    /// The missing pieces, with the rarest one first.
    order: Vec<u32>,
    sorted: Option<Duration>,
    suspects: BTreeMap<u32, Suspects>,
    budget: Budget,
}

/// A peer that can send blocks.
#[derive(Clone, Copy, Debug)]
pub struct Sender<'a> {
    pub key: Key,
    pub bits: &'a Bits,
    /// The blocks that the peer still has to send.
    pub asked: &'a [(Block, Duration)],
}

impl Picker {
    pub fn new(count: u32, budget: Budget) -> Self {
        Self {
            have: Bits::new(count),
            partial: Bits::new(count),
            wanted: Bits::new(count),
            peers: vec![0; count as usize],
            active: BTreeMap::new(),
            writing: BTreeMap::new(),
            order: Vec::new(),
            sorted: None,
            suspects: BTreeMap::new(),
            budget,
        }
    }

    pub const fn have(&self) -> &Bits {
        &self.have
    }

    pub const fn partial(&self) -> &Bits {
        &self.partial
    }

    /// Returns the pieces that others can get.
    pub fn offered(&self) -> Bits {
        let mut offered = self.have.clone();
        self.partial.iter().for_each(|piece| _ = offered.remove(piece));
        offered
    }

    pub fn offers(&self, piece: u32) -> bool {
        self.have.has(piece) && !self.partial.has(piece)
    }

    /// Whether all wanted pieces are here.
    pub fn is_complete(&self) -> bool {
        self.wanted.set() > 0 && !self.have.lacks_one_of(&self.wanted, &self.wanted)
    }

    pub fn wants(&self, piece: u32) -> bool {
        self.wanted.has(piece) && !self.have.has(piece)
    }

    /// Whether somebody with these pieces has one that is missing here.
    pub fn is_useful(&self, bits: &Bits) -> bool {
        self.have.lacks_one_of(bits, &self.wanted)
    }

    /// Returns the pieces that are partly here, with the number of bytes.
    pub fn active(&self) -> impl Iterator<Item = (u32, u64)> + '_ {
        self.active.iter().map(|(piece, active)| {
            let size = active.content.len() as u64;
            (*piece, size.saturating_sub(active.missing as u64 * u64::from(BLOCK)))
        })
    }

    /// Sets the pieces that are complete after a start or a check.
    pub fn set_have(&mut self, have: Bits, partial: Bits) {
        (self.have, self.partial) = (have, partial);
        self.sorted = None;
    }

    pub fn set_wanted(&mut self, wanted: Bits) {
        self.wanted = wanted;
        let is_wanted = |piece: &u32| self.wanted.has(*piece);
        self.active.retain(|piece, _| is_wanted(piece));
        self.sorted = None;
    }

    /// Forgets a piece, for example because its file is not there.
    pub fn lose(&mut self, piece: u32) {
        self.partial.remove(piece);
        if self.have.remove(piece) {
            self.sorted = None;
        }
    }

    /// Frees the memory of a piece that is on the disk or could not be written.
    pub fn end_write(&mut self, piece: u32) {
        self.writing.remove(&piece);
    }

    /// Notes a piece on the disk.
    pub fn finish(&mut self, piece: u32, is_partial: bool) {
        self.have.insert(piece);
        if is_partial {
            self.partial.insert(piece);
        }
    }

    /// Notes the pieces of a new peer.
    pub fn join(&mut self, bits: &Bits) {
        if !bits.is_full() {
            bits.iter().for_each(|piece| self.count(piece, 1));
        }
    }

    pub fn leave(&mut self, bits: &Bits) {
        if !bits.is_full() {
            bits.iter().for_each(|piece| self.count(piece, -1));
        }
    }

    /// Notes one more piece of a peer, whose pieces are `bits` now.
    pub fn grow(&mut self, piece: u32, bits: &Bits) {
        self.count(piece, 1);
        if bits.is_full() {
            bits.iter().for_each(|piece| self.count(piece, -1));
        }
    }

    fn count(&mut self, piece: u32, change: i32) {
        if let Some(count) = self.peers.get_mut(piece as usize) {
            *count = count.saturating_add_signed(change);
        }
    }

    fn sort(&mut self, now: Duration, random: &mut fastrand::Rng) {
        let rest = REST * (1 + self.have.count() / PIECES_FOR_A_SECOND);
        if self.sorted.is_some_and(|sorted| now < sorted + rest) {
            return;
        }
        self.sorted = Some(now);
        let is_missing = |piece: &u32| {
            let is_here = self.active.contains_key(piece) || self.writing.contains_key(piece);
            self.wants(*piece) && !is_here
        };
        self.order = (0..self.have.count()).filter(is_missing).collect();
        random.shuffle(&mut self.order);
        if self.have.set() >= FIRST {
            self.order.sort_by_key(|piece| self.peers[*piece as usize]);
        }
    }

    /// Returns the next blocks that a peer sends. `hash` and `size` describe a piece.
    pub fn pick(
        &mut self,
        sender: Sender<'_>,
        count: usize,
        now: Duration,
        random: &mut fastrand::Rng,
        piece: impl Fn(u32) -> Option<(PieceHash, u32)>,
    ) -> Vec<Block> {
        let mut found = Vec::new();
        while found.len() < count {
            let Some(next) = self.piece_for(sender, now, random, &piece) else { break };
            let Some(active) = self.active.get_mut(&next) else { break };
            for index in 0..active.slots.len() {
                if found.len() == count || active.free == 0 {
                    break;
                }
                if active.slots[index] == Slot::Free {
                    active.slots[index] = Slot::Asked(1);
                    active.free -= 1;
                    found.push(active.block(next, index));
                }
            }
        }
        if found.is_empty() && self.is_ending() {
            self.copy(sender, count, &mut found);
        }
        found
    }

    /// Returns a piece with free blocks for a peer.
    fn piece_for(
        &mut self,
        sender: Sender<'_>,
        now: Duration,
        random: &mut fastrand::Rng,
        describe: impl Fn(u32) -> Option<(PieceHash, u32)>,
    ) -> Option<u32> {
        let free = self.active.iter_mut();
        let mut free = free.filter(|(piece, active)| active.free > 0 && sender.bits.has(**piece));
        let (mut left, mut shared) = (None, None);
        let own = free.find_map(|(piece, active)| {
            if active.owner.is_none() {
                left = left.or(Some(*piece));
            } else if !active.is_alone {
                shared = shared.or(Some(*piece));
            }
            (active.owner == Some(sender.key)).then_some(*piece)
        });
        if own.is_some() {
            return own;
        }
        if let Some(active) = left.and_then(|left| self.active.get_mut(&left)) {
            active.owner = Some(sender.key);
            return left;
        }
        self.sort(now, random);
        let is_next = |piece: &u32| {
            sender.bits.has(*piece)
                && self.wants(*piece)
                && !self.active.contains_key(piece)
                && !self.writing.contains_key(piece)
        };
        let next = self.order.iter().copied().find(is_next);
        let Some((next, (hash, size))) = next.and_then(|next| Some((next, describe(next)?))) else {
            return shared;
        };
        let is_first = self.active.is_empty() && self.writing.is_empty();
        let share = self.budget.take(size, is_first).or_else(|| {
            self.make_room();
            self.budget.take(size, is_first)
        });
        let Some(share) = share else { return shared };
        let blocks = size.div_ceil(BLOCK) as usize;
        self.active.insert(
            next,
            Active {
                content: vec![0; size as usize],
                slots: vec![Slot::Free; blocks],
                from: vec![Ipv4Addr::UNSPECIFIED.into(); blocks],
                free: blocks,
                missing: blocks,
                owner: Some(sender.key),
                is_alone: self.suspects.contains_key(&next),
                hasher: Hasher::new(hash),
                hashed: 0,
                share,
            },
        );
        Some(next)
    }

    /// Drops a piece without open requests. The peers that have it may never come back.
    fn make_room(&mut self) {
        let is_idle = |active: &Active| {
            active.owner.is_none()
                && !active.slots.iter().any(|slot| matches!(slot, Slot::Asked(_)))
        };
        let mut idle = self.active.iter().filter(|(_, active)| is_idle(active));
        if let Some(piece) = idle.next().map(|(piece, _)| *piece) {
            self.active.remove(&piece);
            self.sorted = None;
        }
    }

    /// Whether each missing block is on its way.
    fn is_ending(&self) -> bool {
        let is_started = self.active.values().all(|active| active.free == 0);
        let known = self.active.len() + self.writing.len();
        let is_missing = |piece: &u32| {
            let is_here = self.active.contains_key(piece) || self.writing.contains_key(piece);
            self.wants(*piece) && !is_here
        };
        is_started && known > 0 && !self.order.iter().any(is_missing)
    }

    /// Adds blocks that other peers also have to send.
    fn copy(&mut self, sender: Sender<'_>, count: usize, found: &mut Vec<Block>) {
        let active = self.active.iter_mut();
        for (piece, active) in active.filter(|(piece, _)| sender.bits.has(**piece)) {
            if active.is_alone && active.owner != Some(sender.key) {
                continue;
            }
            for index in 0..active.slots.len() {
                let block = active.block(*piece, index);
                if let Slot::Asked(copies) = active.slots[index]
                    && copies < MOST_COPIES
                    && !sender.asked.iter().any(|(asked, _)| *asked == block)
                {
                    active.slots[index] = Slot::Asked(copies + 1);
                    found.push(block);
                    if found.len() == count {
                        return;
                    }
                }
            }
        }
    }

    /// Returns the number of peers that have to send a block.
    pub fn copies(&self, block: Block) -> u8 {
        let active = self.active.get(&block.piece);
        match active.and_then(|active| active.slots.get((block.begin / BLOCK) as usize)) {
            Some(Slot::Asked(copies)) => *copies,
            _ => 0,
        }
    }

    /// Notes that a peer does not send these blocks anymore.
    pub fn release(&mut self, blocks: impl IntoIterator<Item = Block>) {
        for block in blocks {
            let index = (block.begin / BLOCK) as usize;
            let Some(active) = self.active.get_mut(&block.piece) else { continue };
            match active.slots.get_mut(index) {
                Some(Slot::Asked(copies)) if *copies > 1 => *copies -= 1,
                Some(slot @ Slot::Asked(_)) => {
                    *slot = Slot::Free;
                    active.free += 1;
                }
                _ => {}
            }
        }
    }

    /// Makes the pieces of a peer free for others.
    pub fn abandon(&mut self, key: Key) {
        self.active.values_mut().filter(|active| active.owner == Some(key)).for_each(|active| {
            active.owner = None;
        });
        // A piece without a block only needs memory.
        let count = self.active.len();
        self.active.retain(|_, active| active.owner.is_some() || active.free < active.slots.len());
        if self.active.len() < count {
            self.sorted = None;
        }
    }

    /// Adds a block, and checks the piece if it is complete.
    pub fn receive(
        &mut self,
        block: Block,
        content: &[u8],
        from: IpAddr,
        hash: Option<PieceHash>,
    ) -> Arrival {
        let index = (block.begin / BLOCK) as usize;
        let Some(active) = self.active.get_mut(&block.piece) else { return Arrival::Useless };
        let is_expected = active.slots.get(index).is_some_and(|slot| *slot != Slot::Here);
        if !is_expected || active.block(block.piece, index) != block {
            return Arrival::Useless;
        }
        if active.slots[index] == Slot::Free {
            active.free -= 1;
        }
        active.slots[index] = Slot::Here;
        active.from[index] = from;
        active.missing -= 1;
        let begin = block.begin as usize;
        active.content[begin..begin + content.len()].copy_from_slice(content);
        active.hash();
        if active.missing > 0 {
            return Arrival::More;
        }
        let Some(active) = self.active.remove(&block.piece) else { return Arrival::Useless };
        let parts = || active.content.chunks(BLOCK as usize).zip(&active.from).enumerate();
        if hash.is_some_and(|hash| active.hasher.is(hash)) {
            let suspects = self.suspects.remove(&block.piece).unwrap_or_default();
            let parts: Vec<_> = parts().map(|(_, (content, _))| content).collect();
            let is_wrong = |(index, _, hash): &(usize, IpAddr, [u8; 20])| {
                parts.get(*index).is_none_or(|part| *hash != *Sha1::digest(part))
            };
            let liars = suspects.into_iter().filter(is_wrong).map(|(_, from, _)| from).collect();
            self.writing.insert(block.piece, active.share);
            return Arrival::Correct { content: active.content.into(), liars };
        }
        self.sorted = None;
        let first = active.from[0];
        if active.from.iter().all(|from| *from == first) {
            return Arrival::Wrong { liar: Some(first) };
        }
        let hashes =
            parts().map(|(index, (content, from))| (index, *from, Sha1::digest(content).into()));
        let suspects = self.suspects.entry(block.piece).or_default();
        if suspects.len() > MOST_SUSPECTS {
            suspects.clear();
        }
        suspects.extend(hashes);
        Arrival::Wrong { liar: None }
    }

    /// Drops all pieces that are not complete.
    pub fn clear(&mut self) {
        self.active.clear();
        self.sorted = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIECE: u32 = BLOCK * 4;

    fn picker(count: u32, limit: u64) -> Picker {
        let mut picker = Picker::new(count, Budget::new(limit));
        picker.set_wanted(Bits::full(count));
        picker
    }

    fn bits(count: u32, pieces: &[u32]) -> Bits {
        let mut bits = Bits::new(count);
        for piece in pieces {
            bits.insert(*piece);
        }
        bits
    }

    /// Returns the correct hash of a piece of zeros.
    fn hash() -> PieceHash {
        PieceHash::V1(Sha1::digest(vec![0; PIECE as usize]).into())
    }

    fn pick(picker: &mut Picker, key: Key, bits: &Bits, count: usize) -> Vec<(u32, u32)> {
        let sender = Sender { key, bits, asked: &[] };
        let now = Duration::from_secs(key * 100);
        let mut random = fastrand::Rng::with_seed(key);
        let blocks = picker.pick(sender, count, now, &mut random, |_| Some((hash(), PIECE)));
        blocks.into_iter().map(|block| (block.piece, block.begin / BLOCK)).collect()
    }

    fn send(picker: &mut Picker, piece: u32, index: u32, from: u8, byte: u8) -> Arrival {
        let block = Block { piece, begin: index * BLOCK, length: BLOCK };
        let from = [10, 0, 0, from].into();
        picker.receive(block, &[byte; BLOCK as usize], from, Some(hash()))
    }

    #[test]
    fn the_rarest_piece_is_first() {
        let mut picker = picker(10, 1 << 30);
        // The first pieces are in any order.
        picker.set_have(bits(10, &[0, 1, 2, 3]), Bits::new(10));
        for pieces in [&[4, 5, 6, 7, 8][..], &[4, 5, 6, 8], &[4, 6, 8]] {
            picker.join(&bits(10, pieces));
        }
        picker.join(&Bits::full(10));
        let order = [9, 7, 5];
        for (key, expected) in (1..).zip(order) {
            assert_eq!(pick(&mut picker, key, &Bits::full(10), 1), [(expected, 0)]);
        }
        assert_eq!(pick(&mut picker, 7, &bits(10, &[4, 0]), 5).len(), 4);
    }

    #[test]
    fn each_peer_has_its_own_piece_until_the_end() {
        let mut picker = picker(2, 1 << 30);
        let all = Bits::full(2);
        let first = pick(&mut picker, 1, &all, 3);
        let second = pick(&mut picker, 2, &all, 3);
        assert!(first.iter().all(|(piece, _)| *piece == first[0].0));
        assert!(second.iter().all(|(piece, _)| *piece == second[0].0 && *piece != first[0].0));
        // The third one helps the others, and then asks for the same blocks.
        assert_eq!(pick(&mut picker, 3, &all, 9).len(), 2);
        assert_eq!(pick(&mut picker, 4, &all, 9).len(), 8);
        let block = Block { piece: 0, begin: 0, length: BLOCK };
        assert_eq!(picker.copies(block), 2);
        picker.release([block]);
        assert_eq!(picker.copies(block), 1);
    }

    #[test]
    fn the_memory_has_a_limit() {
        let mut picker = picker(20, u64::from(PIECE) * 2);
        let all = Bits::full(20);
        assert_eq!(pick(&mut picker, 1, &all, 100).len(), 8);
        assert_eq!(pick(&mut picker, 2, &all, 1), []);
        assert_eq!(picker.budget.used(), u64::from(PIECE) * 2);
        // A piece that nobody can complete makes room for another one.
        let block = |piece, index| Block { piece, begin: index * BLOCK, length: BLOCK };
        let pieces: Vec<u32> = picker.active().map(|(piece, _)| piece).collect();
        assert!(matches!(send(&mut picker, pieces[0], 0, 1, 0), Arrival::More));
        picker.release(pieces.iter().flat_map(|piece| (0..4).map(|index| block(*piece, index))));
        picker.abandon(1);
        assert_eq!(picker.budget.used(), PIECE.into());
        let mut others = all.clone();
        others.remove(pieces[0]);
        assert_eq!(pick(&mut picker, 3, &others, 100).len(), 8);
        assert!(picker.active().all(|(piece, _)| piece != pieces[0]));
        picker.clear();
        assert_eq!(picker.budget.used(), 0);
    }

    #[test]
    fn the_source_of_a_wrong_block_is_found() {
        let mut picker = picker(1, 1 << 30);
        let all = Bits::full(1);
        assert_eq!(pick(&mut picker, 1, &all, 9).len(), 4);
        for (index, from, byte) in [(0, 1, 0), (1, 2, 0), (2, 3, 9)] {
            assert!(matches!(send(&mut picker, 0, index, from, byte), Arrival::More));
        }
        let arrival = send(&mut picker, 0, 3, 1, 0);
        assert!(matches!(arrival, Arrival::Wrong { liar: None }), "{arrival:?}");
        // The next try has only one peer.
        assert_eq!(pick(&mut picker, 5, &all, 2).len(), 2);
        assert_eq!(pick(&mut picker, 6, &all, 9), []);
        for index in 0..3 {
            assert!(matches!(send(&mut picker, 0, index, 1, 0), Arrival::More));
        }
        assert!(matches!(send(&mut picker, 0, 0, 1, 0), Arrival::Useless));
        let Arrival::Correct { liars, .. } = send(&mut picker, 0, 3, 1, 0) else {
            panic!("the piece is not correct");
        };
        assert_eq!(liars, [IpAddr::from([10, 0, 0, 3])]);
        assert_eq!(picker.budget.used(), PIECE.into());
        picker.end_write(0);
        assert_eq!(picker.budget.used(), 0);
    }

    #[test]
    fn a_piece_from_one_liar_is_enough() {
        let mut picker = picker(1, 1 << 30);
        assert_eq!(pick(&mut picker, 1, &Bits::full(1), 9).len(), 4);
        for index in 0..3 {
            assert!(matches!(send(&mut picker, 0, index, 7, 1), Arrival::More));
        }
        let Arrival::Wrong { liar } = send(&mut picker, 0, 3, 7, 1) else {
            panic!("it is correct")
        };
        assert_eq!(liar, Some([10, 0, 0, 7].into()));
        assert_eq!(picker.budget.used(), 0);
    }
}
