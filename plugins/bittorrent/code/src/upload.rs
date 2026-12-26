//! The parts of the files that peers want, which stay in memory for a while. All torrents share them.

use std::collections::{BTreeSet, VecDeque};

use bytes::{Bytes, BytesMut};

use crate::hash::InfoHash;
use crate::wire::Block;

/// The size of a part that the client reads at once. Peers want blocks in order.
pub const CHUNK: u32 = 128 * 1024;
/// The number of parts in memory for all torrents.
const MOST_CHUNKS: usize = 128;
/// The number of parts that wait for the disk for each torrent.
const MOST_READS: usize = 16;

/// A piece of a torrent, and the number of a part in it.
type Name = (InfoHash, u32, u32);

#[derive(Debug, Default)]
pub struct Cache {
    /// The last used part is at the end.
    chunks: VecDeque<(Name, Bytes)>,
    reading: BTreeSet<Name>,
}

fn names(hash: InfoHash, block: Block) -> impl Iterator<Item = Name> {
    let last = (block.begin + block.length.max(1) - 1) / CHUNK;
    (block.begin / CHUNK..=last).map(move |chunk| (hash, block.piece, chunk))
}

impl Cache {
    /// Returns the content of a block, if it is in memory.
    pub fn get(&mut self, hash: InfoHash, block: Block) -> Option<Bytes> {
        let mut parts = Vec::new();
        for name in names(hash, block) {
            let place = self.chunks.iter().rposition(|(own, _)| *own == name)?;
            let chunk = name.2;
            let found = self.chunks.remove(place)?;
            let start = block.begin.max(chunk * CHUNK) - chunk * CHUNK;
            let end = (block.begin + block.length).min((chunk + 1) * CHUNK) - chunk * CHUNK;
            let is_there = end as usize <= found.1.len();
            parts.extend(is_there.then(|| found.1.slice(start as usize..end as usize)));
            self.chunks.push_back(found);
        }
        if parts.len() < 2 {
            return parts.pop();
        }
        let mut content = BytesMut::with_capacity(block.length as usize);
        for part in &parts {
            content.extend_from_slice(part);
        }
        Some(content.freeze())
    }

    /// Returns the parts that the client has to read for a block, with their starts.
    pub fn missing(&mut self, hash: InfoHash, block: Block) -> Vec<(u32, u32)> {
        let mut missing = Vec::new();
        for name in names(hash, block) {
            let is_known = self.chunks.iter().any(|(known, _)| *known == name);
            let reads = self.reading.range((hash, 0, 0)..=(hash, u32::MAX, u32::MAX)).count();
            if !is_known && reads < MOST_READS && self.reading.insert(name) {
                missing.push((name.1, name.2 * CHUNK));
            }
        }
        missing
    }

    pub fn add(&mut self, hash: InfoHash, piece: u32, begin: u32, content: Bytes) {
        let name = (hash, piece, begin / CHUNK);
        if self.reading.remove(&name) {
            if self.chunks.len() >= MOST_CHUNKS {
                self.chunks.pop_front();
            }
            self.chunks.push_back((name, content));
        }
    }

    pub fn size(&self) -> u64 {
        self.chunks.iter().map(|(_, content)| content.len() as u64).sum()
    }

    /// Forgets the parts of a torrent.
    pub fn forget(&mut self, hash: InfoHash) {
        self.chunks.retain(|((own, ..), _)| *own != hash);
        self.reading.retain(|(own, ..)| *own != hash);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: InfoHash = InfoHash([1; 20]);

    fn block(begin: u32, length: u32) -> Block {
        Block { piece: 3, begin, length }
    }

    #[test]
    fn a_block_can_be_in_two_parts() {
        let mut cache = Cache::default();
        let long = block(CHUNK - 2, 5);
        assert_eq!(cache.get(HASH, long), None);
        assert_eq!(cache.missing(HASH, long), [(3, 0), (3, CHUNK)]);
        assert_eq!(cache.missing(HASH, long), []);
        cache.add(HASH, 3, 0, Bytes::from(vec![1; CHUNK as usize]));
        assert_eq!(cache.get(HASH, long), None);
        cache.add(HASH, 3, CHUNK, Bytes::from(vec![2; 10]));
        assert_eq!(cache.get(HASH, long).as_deref(), Some(&[1, 1, 2, 2, 2][..]));
        assert_eq!(cache.get(HASH, block(CHUNK, 10)).as_deref(), Some(&[2; 10][..]));
        assert_eq!(cache.get(InfoHash([2; 20]), long), None);
        cache.forget(HASH);
        assert_eq!(cache.get(HASH, long), None);
    }

    #[test]
    fn all_torrents_share_the_memory() {
        let mut cache = Cache::default();
        for number in 0..1000 {
            let hash = InfoHash([u8::try_from(number % 60).unwrap(); 20]);
            let block = Block { piece: number, begin: 0, length: 1 };
            assert_eq!(cache.missing(hash, block), [(number, 0)]);
            cache.add(hash, number, 0, Bytes::from_static(&[0]));
        }
        assert_eq!(cache.chunks.len(), MOST_CHUNKS);
        for hash in [HASH, InfoHash([2; 20])] {
            let chunks = (0..1000).map(|chunk| block(chunk * CHUNK, 1));
            let reads = chunks.filter(|block| !cache.missing(hash, *block).is_empty());
            assert_eq!(reads.count(), MOST_READS);
        }
        cache.add(HASH, 3, 2000 * CHUNK, Bytes::new());
        assert_eq!(cache.chunks.len(), MOST_CHUNKS);
    }
}
