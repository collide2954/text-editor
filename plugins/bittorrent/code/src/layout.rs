//! The places of the pieces in the files.

use std::ops::Range;

/// The maximum number of pieces. Each one has at least 20 bytes in the description of a torrent, so that
/// the largest description has 210,000 pieces.
const MOST_PIECES: u32 = 1 << 18;

/// A file of a torrent in the order of its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extent {
    /// The position in the whole content.
    pub start: u64,
    pub size: u64,
    /// Whether the file is on the disk. Padding only moves the next file to the start of a piece.
    pub is_stored: bool,
}

/// A part of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    /// The number of the file, or `None` for zeros that are not on the disk.
    pub file: Option<usize>,
    pub start: u64,
    pub length: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    piece_length: u32,
    files: Vec<Extent>,
    /// Whether each file starts with a piece of its own, as in version 2.
    is_aligned: bool,
    count: u32,
}

impl Layout {
    /// Returns `None` if there are too many pieces.
    pub fn new(piece_length: u32, sizes: &[(u64, bool)], is_aligned: bool) -> Option<Self> {
        let length = u64::from(piece_length.max(1));
        let (mut files, mut end) = (Vec::new(), 0_u64);
        for (size, is_stored) in sizes.iter().copied() {
            if is_aligned && size > 0 {
                end = end.checked_next_multiple_of(length)?;
            }
            files.push(Extent { start: end, size, is_stored });
            end = end.checked_add(size)?;
        }
        let count = end.div_ceil(length).try_into().ok().filter(|count| *count <= MOST_PIECES)?;
        Some(Self { piece_length: piece_length.max(1), files, is_aligned, count })
    }

    pub const fn piece_length(&self) -> u32 {
        self.piece_length
    }

    /// Returns the number of pieces.
    pub const fn count(&self) -> u32 {
        self.count
    }

    pub fn files(&self) -> &[Extent] {
        &self.files
    }

    fn start(&self, piece: u32) -> u64 {
        u64::from(piece) * u64::from(self.piece_length)
    }

    /// Returns the number of the last file that starts at or before a position and is not empty.
    fn file_at(&self, position: u64) -> Option<usize> {
        let after = self.files.partition_point(|file| file.start <= position);
        self.files[..after].iter().rposition(|file| file.size > 0)
    }

    /// Returns the size of a piece. The last piece is shorter, and the last one of each file in
    /// version 2.
    pub fn piece_size(&self, piece: u32) -> u32 {
        let start = self.start(piece);
        let last =
            if self.is_aligned { self.file_at(start) } else { self.files.len().checked_sub(1) };
        let end = last.map_or(0, |last| self.files[last].start + self.files[last].size);
        let rest = end.saturating_sub(start).min(self.piece_length.into());
        if piece < self.count { rest.try_into().unwrap_or(self.piece_length) } else { 0 }
    }

    /// Returns the size of all pieces in a range.
    pub fn size(&self) -> u64 {
        if self.is_aligned {
            self.files.iter().map(|file| file.size).sum()
        } else {
            self.files.last().map_or(0, |last| last.start + last.size)
        }
    }

    /// Returns the parts of the files for a range of a piece.
    pub fn parts(&self, piece: u32, begin: u32, length: u32) -> Vec<Part> {
        let mut position = self.start(piece) + u64::from(begin);
        let end = position + u64::from(length);
        let mut parts = Vec::new();
        let first = self.file_at(position).unwrap_or(0);
        for (index, file) in self.files.iter().enumerate().skip(first) {
            if position >= end || file.start > position {
                break;
            }
            let size = end.min(file.start + file.size).saturating_sub(position);
            if let Some(length) = u32::try_from(size).ok().filter(|length| *length > 0) {
                let start = position - file.start;
                parts.push(Part { file: file.is_stored.then_some(index), start, length });
                position += size;
            }
        }
        parts
    }

    /// Returns the pieces with content of a file.
    pub fn pieces(&self, file: usize) -> Range<u32> {
        let Some(file) = self.files.get(file).filter(|file| file.size > 0) else { return 0..0 };
        let length = u64::from(self.piece_length);
        let number = |piece: u64| u32::try_from(piece).unwrap_or(self.count);
        number(file.start / length)..number((file.start + file.size).div_ceil(length))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn stored(sizes: &[u64]) -> Vec<(u64, bool)> {
        sizes.iter().map(|size| (*size, true)).collect()
    }

    #[test]
    fn a_piece_goes_over_the_end_of_a_file() {
        let layout = Layout::new(10, &stored(&[4, 0, 3, 18]), false).unwrap();
        assert_eq!((layout.count(), layout.size()), (3, 25));
        assert_eq!([0, 1, 2, 3].map(|piece| layout.piece_size(piece)), [10, 10, 5, 0]);
        let part = |file, start, length| Part { file: Some(file), start, length };
        assert_eq!(layout.parts(0, 0, 10), [part(0, 0, 4), part(2, 0, 3), part(3, 0, 3)]);
        assert_eq!(layout.parts(0, 5, 3), [part(2, 1, 2), part(3, 0, 1)]);
        assert_eq!(layout.parts(2, 0, 5), [part(3, 13, 5)]);
        assert_eq!([0, 1, 2, 3].map(|file| layout.pieces(file)), [0..1, 0..0, 0..1, 0..3]);
    }

    #[test]
    fn a_file_of_version_2_starts_with_its_own_piece() {
        let layout = Layout::new(10, &stored(&[4, 0, 23, 10]), true).unwrap();
        assert_eq!((layout.count(), layout.size()), (5, 37));
        assert_eq!([0, 1, 2, 3, 4].map(|piece| layout.piece_size(piece)), [4, 10, 10, 3, 10]);
        assert_eq!(layout.parts(3, 1, 2), [Part { file: Some(2), start: 21, length: 2 }]);
        assert_eq!([0, 1, 2, 3].map(|file| layout.pieces(file)), [0..1, 0..0, 1..4, 4..5]);
    }

    #[test]
    fn padding_is_not_on_the_disk() {
        let layout = Layout::new(10, &[(4, true), (6, false), (10, true)], false).unwrap();
        let parts =
            [Part { file: Some(0), start: 2, length: 2 }, Part { file: None, start: 0, length: 6 }];
        assert_eq!(layout.parts(0, 2, 8), parts);
    }

    #[test]
    fn a_size_without_a_number_is_refused() {
        assert!(Layout::new(10, &stored(&[u64::MAX, 1]), false).is_none());
        assert!(Layout::new(16_384, &stored(&[1 << 60]), false).is_none());
        let largest = u64::from(MOST_PIECES) * 16_384;
        assert!(Layout::new(16_384, &stored(&[largest]), false).is_some());
        assert!(Layout::new(16_384, &stored(&[largest, 1]), true).is_none());
        assert_eq!(Layout::new(10, &[], false).map(|layout| layout.count()), Some(0));
    }

    proptest! {
        #[test]
        fn each_byte_is_in_one_part(
            sizes in proptest::collection::vec((0_u64..50, any::<bool>()), 1..12),
            length in 1_u32..30,
            is_aligned: bool,
        ) {
            let layout = Layout::new(length, &sizes, is_aligned).unwrap();
            let mut covered = vec![0; sizes.len()];
            for piece in 0..layout.count() {
                let size = layout.piece_size(piece);
                prop_assert!(size > 0 && size <= length);
                let parts = layout.parts(piece, 0, size);
                prop_assert_eq!(parts.iter().map(|part| part.length).sum::<u32>(), size);
                for part in parts {
                    if let Some(file) = part.file {
                        prop_assert_eq!(part.start, covered[file]);
                        prop_assert!(layout.pieces(file).contains(&piece));
                        covered[file] += u64::from(part.length);
                    }
                }
            }
            for ((size, is_stored), covered) in sizes.iter().zip(covered) {
                prop_assert_eq!(covered, if *is_stored { *size } else { 0 });
            }
        }
    }
}
