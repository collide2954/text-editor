//! The set of the pieces that somebody has.

use std::fmt;

/// A set of numbers below a fixed count. The first one is the highest bit of the first byte, as in
/// the messages of the peers.
#[derive(Clone, PartialEq, Eq)]
pub struct Bits {
    bytes: Vec<u8>,
    count: u32,
    set: u32,
}

impl Bits {
    pub fn new(count: u32) -> Self {
        Self { bytes: vec![0; count.div_ceil(8) as usize], count, set: 0 }
    }

    pub fn full(count: u32) -> Self {
        let mut bits = Self { bytes: vec![0xff; count.div_ceil(8) as usize], count, set: count };
        if let Some(last) = bits.bytes.last_mut().filter(|_| !count.is_multiple_of(8)) {
            *last = 0xff << (8 - count % 8);
        }
        bits
    }

    /// Reads the bits of another program. Returns `None` if they do not fit to the count.
    pub fn read(bytes: &[u8], count: u32) -> Option<Self> {
        let rest = count % 8;
        let has_more = bytes.last().is_some_and(|last| rest > 0 && last << rest != 0);
        if bytes.len() != count.div_ceil(8) as usize || has_more {
            return None;
        }
        let set = bytes.iter().map(|byte| byte.count_ones()).sum();
        Some(Self { bytes: bytes.to_vec(), count, set })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub const fn count(&self) -> u32 {
        self.count
    }

    /// Returns how many numbers are in the set.
    pub const fn set(&self) -> u32 {
        self.set
    }

    pub const fn is_full(&self) -> bool {
        self.set == self.count
    }

    pub fn has(&self, index: u32) -> bool {
        index < self.count && self.bytes[index as usize / 8] & (0x80 >> (index % 8)) != 0
    }

    /// Adds a number, and returns whether it is new.
    pub fn insert(&mut self, index: u32) -> bool {
        let is_new = index < self.count && !self.has(index);
        if is_new {
            self.bytes[index as usize / 8] |= 0x80 >> (index % 8);
            self.set += 1;
        }
        is_new
    }

    /// Removes a number, and returns whether it was there.
    pub fn remove(&mut self, index: u32) -> bool {
        let is_there = self.has(index);
        if is_there {
            self.bytes[index as usize / 8] &= !(0x80 >> (index % 8));
            self.set -= 1;
        }
        is_there
    }

    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        (0..self.count).filter(|index| self.has(*index))
    }

    /// Whether `other` has a number that is in `wanted`, but not in this set.
    pub fn lacks_one_of(&self, other: &Self, wanted: &Self) -> bool {
        let bytes = self.bytes.iter().zip(&other.bytes).zip(&wanted.bytes);
        bytes.into_iter().any(|((own, other), wanted)| other & wanted & !own != 0)
    }
}

impl fmt::Debug for Bits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Bits({} of {})", self.set, self.count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_number_is_the_highest_bit() {
        let mut bits = Bits::new(10);
        assert!(bits.insert(0) && bits.insert(9) && !bits.insert(9) && !bits.insert(10));
        assert_eq!((bits.bytes(), bits.set()), (&[0x80, 0x40][..], 2));
        assert_eq!(bits.iter().collect::<Vec<_>>(), [0, 9]);
        assert!(bits.remove(0) && !bits.remove(0) && !bits.remove(77));
        assert!(bits.has(9) && !bits.has(0) && !bits.has(10));
    }

    #[test]
    fn a_full_set_has_no_bits_after_the_end() {
        for count in [0, 1, 7, 8, 9, 64] {
            let full = Bits::full(count);
            assert!(full.is_full() && !full.has(count), "{count}");
            assert_eq!(Bits::read(full.bytes(), count), Some(full), "{count}");
        }
        assert_eq!(Bits::full(9).bytes(), [0xff, 0x80]);
    }

    #[test]
    fn bits_of_another_length_are_refused() {
        assert!(Bits::read(&[0xff], 9).is_none());
        assert!(Bits::read(&[0xff, 0xc0], 9).is_none());
        assert!(Bits::read(&[0xff, 0, 0], 16).is_none());
        assert_eq!(Bits::read(&[0xff, 0x80], 9).map(|bits| bits.set()), Some(9));
    }

    #[test]
    fn somebody_is_useful_only_with_a_wanted_piece() {
        let set = |indexes: &[u32]| {
            let mut bits = Bits::new(20);
            for index in indexes {
                bits.insert(*index);
            }
            bits
        };
        let (own, wanted) = (set(&[1, 2]), set(&[1, 2, 3, 19]));
        assert!(!own.lacks_one_of(&set(&[1, 2, 5]), &wanted));
        assert!(own.lacks_one_of(&set(&[19]), &wanted));
    }
}
