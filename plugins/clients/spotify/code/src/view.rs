//! The views of the plugin. Each function returns the lines for a window of one width.

mod list;
mod now;
mod setup;

use text_editor_interface::text::{cut, length};
use text_editor_interface::{Line, Piece, Tone, ViewId, keys, skeleton};

pub use list::{List, show as show_list};
pub use now::{Now, Shelf};
pub use setup::{Setup, Step};

/// The view with the player and the playlists.
pub const NOW: ViewId = ViewId(1);
/// The view with the tracks of a playlist or an album.
pub const LIST: ViewId = ViewId(2);
/// The view with the steps of the sign-in.
pub const SETUP: ViewId = ViewId(3);

/// The number of cells before the first column.
const INDENT: usize = 2;
/// The number of cells between two columns.
const GAP: usize = 2;
/// The width of the column with the lengths of the tracks.
const TIME: usize = 7;
/// The usual width of a number in this column.
const NUMBER: usize = 4;
/// The smallest width for which the columns have a place.
const NARROWEST: usize = 40;

/// The keys in the view of the player with their actions.
pub const NOW_KEYS: [(&str, &str); 18] = [
    ("SPC", "play or pause"),
    (">", "next track"),
    ("<", "previous track"),
    ("f", "15 seconds forward"),
    ("b", "15 seconds back"),
    ("t", "go to a time"),
    ("+", "louder"),
    ("-", "quieter"),
    ("d", "change the device"),
    ("s", "shuffle"),
    ("r", "repeat"),
    ("/", "search"),
    ("RET", "open the list"),
    ("a", "add to the queue"),
    ("l", "save the track"),
    ("o", "open Spotify"),
    ("g", "update"),
    ("q", "close"),
];

/// The keys in a list of tracks with their actions.
pub const LIST_KEYS: [(&str, &str); 10] = [
    ("RET", "play from here"),
    ("SPC", "play or pause"),
    (">", "next track"),
    ("<", "previous track"),
    ("a", "add to the queue"),
    ("l", "save the track"),
    ("/", "search"),
    ("o", "open Spotify"),
    ("g", "read the list again"),
    ("q", "close"),
];

pub const SETUP_KEYS: [(&str, &str); 5] = [
    ("o", "open the dashboard"),
    ("i", "enter the client ID"),
    ("s", "sign in"),
    ("y", "paste the address"),
    ("q", "close"),
];

/// The thing in a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// The track that plays.
    Present,
    /// A track in the queue.
    Queued(usize),
    Playlist(usize),
    /// A track in a list.
    Track(usize),
    /// The list itself.
    All,
}

impl Item {
    /// Returns the number of the item for the editor.
    fn number(self) -> u64 {
        let (kind, index) = match self {
            Self::Present => (0, 0),
            Self::All => (1, 0),
            Self::Queued(index) => (2, index),
            Self::Playlist(index) => (3, index),
            Self::Track(index) => (4, index),
        };
        kind << 32 | u64::try_from(index).unwrap_or_default()
    }

    pub fn read(number: u64) -> Option<Self> {
        let index = usize::try_from(number & u64::from(u32::MAX)).ok()?;
        match number >> 32 {
            0 => Some(Self::Present),
            1 => Some(Self::All),
            2 => Some(Self::Queued(index)),
            3 => Some(Self::Playlist(index)),
            4 => Some(Self::Track(index)),
            _ => None,
        }
    }
}

/// Returns the keys and an empty line below them.
fn head(keys: &[(&str, &str)], width: usize) -> Vec<Line> {
    let mut lines = keys::lines(keys, width);
    lines.push(Line::default());
    lines
}

fn text(cell: usize, text: &str, tone: Tone) -> Line {
    Line { pieces: vec![Piece::new(cell, text, tone)], ..Line::default() }
}

/// Returns a line with a problem.
fn problem(reason: &str, width: usize) -> Line {
    text(INDENT, &cut(reason, width.saturating_sub(INDENT)), Tone::Wrong)
}

/// Returns a piece that ends before a cell.
fn right(end: usize, text: &str, tone: Tone) -> Piece {
    Piece::new(end.saturating_sub(length(text)), text, tone)
}

/// The cells where the columns of a table start.
struct Columns {
    starts: Vec<usize>,
    /// The end of the last column, which has its texts at the right side.
    end: usize,
}

impl Columns {
    /// Returns columns with these parts of the width, and one more for a number.
    fn new(first: usize, parts: &[usize], width: usize) -> Self {
        let end = width.max(NARROWEST) - INDENT;
        let space = end.saturating_sub(first + TIME + GAP);
        let all: usize = parts.iter().sum();
        let mut start = first;
        let mut starts = Vec::new();
        for part in parts {
            starts.push(start);
            start += space * part / all.max(1);
        }
        starts.push(start);
        Self { starts, end }
    }

    /// Returns the bars for rows that are still loading.
    fn bars(&self) -> Vec<Line> {
        let places = self.starts.iter().zip(self.starts.iter().skip(1));
        let mut columns: Vec<_> =
            places.map(|(start, end)| (*start, (end - start).saturating_sub(GAP))).collect();
        columns.push((self.end - NUMBER, NUMBER));
        skeleton::lines(&columns, skeleton::ROWS)
    }

    /// Returns the texts of a row, each as long as its column allows, with the number at the end.
    fn row(&self, texts: &[(&str, Tone)], number: &str) -> Vec<Piece> {
        let places = self.starts.iter().zip(self.starts.iter().skip(1)).zip(texts);
        let piece = |((start, end), (text, tone)): ((&usize, &usize), &(&str, Tone))| {
            Piece::new(*start, cut(text, (end - start).saturating_sub(GAP)), *tone)
        };
        let mut pieces: Vec<_> = places.map(piece).collect();
        pieces.push(right(self.end, number, Tone::Quiet));
        pieces.retain(|piece| !piece.text.is_empty());
        pieces
    }
}

#[cfg(test)]
pub mod tests {
    use text_editor_interface::View;

    use super::*;

    /// Returns the texts of the lines in their cells.
    pub fn texts(lines: &[Line]) -> Vec<String> {
        let text = |line: &Line| {
            line.pieces.iter().fold(String::new(), |text, piece| {
                let cell = usize::from(piece.cell);
                assert!(length(&text) <= cell, "{line:?}");
                let space = " ".repeat(cell - length(&text));
                text + &space + &piece.text
            })
        };
        lines.iter().map(text).collect()
    }

    /// Returns the lines of a view below its keys.
    pub fn below_keys(view: &View) -> Vec<String> {
        let texts = texts(&view.lines);
        let end = texts.iter().position(String::is_empty).unwrap();
        texts[end + 1..].to_vec()
    }

    /// Returns the lines of a view below its logo.
    pub fn below_logo(view: &View) -> Vec<String> {
        let lines = below_keys(view);
        assert_eq!(lines[..3], ["  Spotify", "", ""]);
        lines[3..].to_vec()
    }

    #[test]
    fn an_item_comes_back_from_its_number() {
        for item in
            [Item::Present, Item::All, Item::Queued(0), Item::Playlist(7), Item::Track(9999)]
        {
            assert_eq!(Item::read(item.number()), Some(item));
        }
        assert_eq!(Item::read(u64::MAX), None);
    }

    #[test]
    fn each_view_explains_its_keys() {
        let manifest: Vec<_> = include_str!("../../plugin.toml").split("[[command]]").collect();
        for (kind, own) in [
            ("spotify", &NOW_KEYS[..]),
            ("spotify-list", &LIST_KEYS),
            ("spotify-setup", &SETUP_KEYS),
        ] {
            let is_here = |command: &&&str| command.contains(&format!("\"{kind}\""));
            let key = |command: &&str| {
                let keys = command.lines().find_map(|line| line.strip_prefix("keys = [\""))?;
                Some(keys.split('"').next()?.to_owned())
            };
            let mut keys: Vec<_> = manifest.iter().filter(is_here).filter_map(key).collect();
            let mut explained: Vec<_> = own.iter().map(|(key, _)| (*key).to_owned()).collect();
            // The editor has this key itself.
            explained.retain(|key| key != "q");
            keys.sort();
            explained.sort();
            assert_eq!(keys, explained, "{kind}");
        }
    }
}
