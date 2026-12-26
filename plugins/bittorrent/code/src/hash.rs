//! The hashes of torrents and of their pieces.

use std::fmt;

use sha1::{Digest as _, Sha1};
use sha2::{Digest as _, Sha256};

/// The size of a block, which is the content of one request. A tree of version 2 also has one leaf for
/// each block.
pub const BLOCK: u32 = 16 * 1024;

/// A node in a tree of version 2.
pub type Leaf = [u8; 32];

/// The ID of a torrent for trackers, peers and the hash table. A torrent of version 2 uses the start
/// of its longer hash.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InfoHash(pub [u8; 20]);

impl InfoHash {
    /// Returns the hash of an info dictionary of version 1.
    pub fn v1(info: &[u8]) -> Self {
        Self(Sha1::digest(info).into())
    }

    /// Returns the hash of an info dictionary of version 2.
    pub fn v2(info: &[u8]) -> Self {
        let hash: Leaf = Sha256::digest(info).into();
        let mut start = [0; 20];
        start.copy_from_slice(&hash[..20]);
        Self(start)
    }

    /// Reads 40 hexadecimal digits, or 32 characters of the base 32.
    pub fn read(text: &str) -> Option<Self> {
        let base = match text.len() {
            40 => 16,
            32 => 32,
            _ => return None,
        };
        let digit = |character: char| match (base, character.to_ascii_lowercase()) {
            (32, letter @ 'a'..='z') => Some(u32::from(letter) - u32::from('a')),
            (32, number @ '2'..='7') => Some(u32::from(number) - u32::from('2') + 26),
            (16, character) => character.to_digit(16),
            _ => None,
        };
        let (mut hash, mut place, mut rest, mut bits) = ([0; 20], 0, 0, 0);
        for character in text.chars() {
            rest = (rest * base + digit(character)?) & 0xffff;
            bits += base.ilog2();
            if bits >= 8 {
                bits -= 8;
                hash[place] = ((rest >> bits) & 0xff).try_into().ok()?;
                place += 1;
            }
        }
        Some(Self(hash))
    }
}

impl fmt::Display for InfoHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for InfoHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "InfoHash({self})")
    }
}

/// The correct hash of a piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PieceHash {
    V1([u8; 20]),
    /// The root of a tree with this number of leaves.
    V2(Leaf, u32),
}

/// Computes the hash of a piece from its content, which arrives in order.
#[derive(Clone, Debug)]
pub enum Hasher {
    V1(Sha1),
    V2 { leaves: Vec<Leaf>, leaf: Sha256, filled: u32 },
}

impl Hasher {
    pub fn new(wanted: PieceHash) -> Self {
        match wanted {
            PieceHash::V1(_) => Self::V1(Sha1::new()),
            PieceHash::V2(..) => Self::V2 { leaves: Vec::new(), leaf: Sha256::new(), filled: 0 },
        }
    }

    pub fn update(&mut self, mut content: &[u8]) {
        match self {
            Self::V1(hasher) => hasher.update(content),
            Self::V2 { leaves, leaf, filled } => {
                while !content.is_empty() {
                    let (part, rest) =
                        content.split_at(content.len().min((BLOCK - *filled) as usize));
                    leaf.update(part);
                    // A part is not longer than a block.
                    *filled += u32::try_from(part.len()).unwrap_or(BLOCK);
                    if *filled == BLOCK {
                        leaves.push(leaf.finalize_reset().into());
                        *filled = 0;
                    }
                    content = rest;
                }
            }
        }
    }

    /// Whether the content had this hash.
    pub fn is(self, wanted: PieceHash) -> bool {
        match (self, wanted) {
            (Self::V1(hasher), PieceHash::V1(hash)) => hash == *hasher.finalize(),
            (Self::V2 { mut leaves, leaf, filled }, PieceHash::V2(hash, count)) => {
                if filled > 0 {
                    leaves.push(leaf.finalize().into());
                }
                root(leaves, count, [0; 32]) == hash
            }
            _ => false,
        }
    }
}

/// Returns the root of a tree. `count` is the number of its leaves, which is a power of two, and
/// `missing` replaces the ones that are not there.
pub fn root(mut leaves: Vec<Leaf>, count: u32, mut missing: Leaf) -> Leaf {
    let parent = |left: &Leaf, right: &Leaf| -> Leaf {
        Sha256::new().chain_update(left).chain_update(right).finalize().into()
    };
    for _ in 0..count.max(1).ilog2() {
        let next = leaves.chunks(2).map(|pair| parent(&pair[0], pair.get(1).unwrap_or(&missing)));
        leaves = next.collect();
        missing = parent(&missing, &missing);
    }
    leaves.first().copied().unwrap_or(missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_has_two_forms() {
        let hex = "c12fe1c06bba254a9dc9f519b335aa7c1367a88a";
        let hash = InfoHash::read(hex).unwrap();
        assert_eq!(hash.to_string(), hex);
        assert_eq!(InfoHash::read(&hex.to_uppercase()), Some(hash));
        assert_eq!(InfoHash::read("YEX6DQDLXISUVHOJ6UM3GNNKPQJWPKEK"), Some(hash));
        assert_eq!(InfoHash::read("yex6dqdlxisuvhoj6um3gnnkpqjwpkek"), Some(hash));
        for wrong in ["", "c12f", &hex.replace('c', "g"), &"1".repeat(32), &"\u{e9}".repeat(20)] {
            assert_eq!(InfoHash::read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn the_hash_does_not_depend_on_the_parts() {
        let content: Vec<u8> = (0..40_000_u32).map(|number| number.to_le_bytes()[0]).collect();
        let v1 = PieceHash::V1(Sha1::digest(&content).into());
        let leaves = content.chunks(BLOCK as usize).map(|block| Sha256::digest(block).into());
        let v2 = PieceHash::V2(root(leaves.collect(), 4, [0; 32]), 4);
        for wanted in [v1, v2] {
            for size in [1, 1000, 16_384, 40_000] {
                let mut hasher = Hasher::new(wanted);
                content.chunks(size).for_each(|part| hasher.update(part));
                assert!(hasher.is(wanted), "{size}");
            }
            let mut hasher = Hasher::new(wanted);
            hasher.update(&content[1..]);
            assert!(!hasher.is(wanted));
        }
        assert!(!Hasher::new(v1).is(v2));
    }

    #[test]
    fn missing_leaves_are_zero() {
        let one = [1; 32];
        let pair =
            |left: Leaf, right: Leaf| -> Leaf { Sha256::digest([left, right].concat()).into() };
        let zeros = pair([0; 32], [0; 32]);
        assert_eq!(root(vec![one], 1, [0; 32]), one);
        assert_eq!(root(vec![one], 4, [0; 32]), pair(pair(one, [0; 32]), zeros));
        assert_eq!(root(vec![one; 3], 4, [0; 32]), pair(pair(one, one), pair(one, [0; 32])));
    }
}
