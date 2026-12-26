//! The explanation of the keys above a list.

use crate::text::length;
use crate::{Line, Piece, Tone};

/// The number of cells before the first column.
const INDENT: usize = 2;
/// The number of cells between two columns.
const GAP: usize = 3;
const MOST_COLUMNS: usize = 4;

/// Returns the keys and their actions, in as many columns as fit into `width` cells.
pub fn lines(keys: &[(&str, &str)], width: usize) -> Vec<Line> {
    let widest = |part: fn(&(&str, &str)) -> usize| keys.iter().map(part).max().unwrap_or(0);
    let action = widest(|(key, _)| length(key)) + 2;
    let column = action + widest(|(_, action)| length(action)) + GAP;
    let columns = (width.saturating_sub(INDENT) + GAP) / column;
    let rows = keys.len().div_ceil(columns.clamp(1, MOST_COLUMNS));
    let piece = |cell: usize, text: &str, tone| Piece {
        cell: u16::try_from(cell).unwrap_or(u16::MAX),
        text: text.into(),
        tone,
    };
    let line = |row| {
        let columns = keys.iter().skip(row).step_by(rows).enumerate();
        let pieces = columns.flat_map(|(index, (key, help))| {
            let cell = INDENT + index * column;
            [piece(cell, key, Tone::Plain), piece(cell + action, help, Tone::Quiet)]
        });
        Line { pieces: pieces.collect(), ..Line::default() }
    };
    (0..rows).map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(width: usize) -> Vec<String> {
        let keys = [("i", "install"), ("RET", "open"), ("q", "close")];
        let text = |line: &Line| {
            line.pieces.iter().fold(String::new(), |text, piece| {
                format!("{text:cell$}{}", piece.text, cell = usize::from(piece.cell))
            })
        };
        lines(&keys, width).iter().map(text).collect()
    }

    #[test]
    fn the_columns_depend_on_the_width() {
        assert_eq!(texts(44), ["  i    install   RET  open      q    close"]);
        assert_eq!(texts(43), ["  i    install   q    close", "  RET  open"]);
        assert_eq!(texts(5), ["  i    install", "  RET  open", "  q    close"]);
        assert_eq!(lines(&[], 80), []);
    }
}
