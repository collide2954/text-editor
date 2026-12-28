//! The gray bars that a view shows in place of content that is still loading.

use crate::text::length;
use crate::{Line, Piece, Tone};

/// The number of rows for a list. The longest list that appears at once is usually longer.
pub const ROWS: usize = 12;
/// The widths of the bars, in tenths of their column. Texts also have different lengths.
const PARTS: [usize; 5] = [9, 6, 8, 5, 7];
/// A column up to this width has bars of the same width, such as a time or a number.
const SHORT: usize = 6;

/// Returns `count` lines with a bar in each column. A column has its first cell and its width, which
/// have to be those of the content, so that nothing moves when it arrives. A column without a width is
/// left out.
pub fn lines(columns: &[(usize, usize)], count: usize) -> Vec<Line> {
    let line = |row| {
        let bars = columns.iter().enumerate().filter(|(_, (_, width))| *width > 0);
        let bar = |(column, (start, width)): (usize, &(usize, usize))| {
            let part = PARTS[(row + 2 * column) % PARTS.len()];
            let width = if *width > SHORT { width * part / 10 } else { *width };
            piece(*start, width)
        };
        Line { pieces: bars.map(bar).collect(), ..Line::default() }
    };
    (0..count).map(line).collect()
}

/// Returns a bar in place of a text with `width` cells.
pub fn piece(start: usize, width: usize) -> Piece {
    Piece::new(start, " ".repeat(width), Tone::Pending)
}

/// Whether a line has a bar.
pub fn is_pending(line: &Line) -> bool {
    line.pieces.iter().any(|piece| piece.tone == Tone::Pending && length(&piece.text) > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_stays_in_its_column() {
        let columns = [(2, 5), (9, 20), (31, 10)];
        let lines = lines(&columns, ROWS);
        assert_eq!(lines.len(), ROWS);
        assert!(lines.iter().all(is_pending));
        for line in &lines {
            for (piece, (start, width)) in line.pieces.iter().zip(columns) {
                assert_eq!(usize::from(piece.cell), start);
                assert!((1..=width).contains(&length(&piece.text)));
            }
            assert_eq!(length(&line.pieces[0].text), 5);
        }
        let widths = |line: &Line| length(&line.pieces[1].text);
        assert_ne!(widths(&lines[0]), widths(&lines[1]));
        assert!(!is_pending(&Line::default()));
        assert_eq!(super::lines(&[(2, 0), (5, 9)], 1)[0].pieces.len(), 1);
    }
}
