//! The parts of a view: columns, numbers and the state of a torrent.

use std::time::Duration;

use text_editor_interface::text::{cut, length, short};
use text_editor_interface::{Line, Piece, Tone};

use crate::torrent::{Phase, Torrent};

/// The cell where all lines start.
pub const INDENT: usize = 2;
/// The number of cells between two columns.
pub const GAP: usize = 2;

/// A column with numbers, which end at the same cell.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub head: &'static str,
    pub width: usize,
}

/// Returns a line with a string that ends before the edge of the window.
pub fn line(start: usize, text: &str, tone: Tone, width: usize) -> Line {
    let text = cut(text, width.saturating_sub(start).max(1));
    Line { pieces: vec![Piece::new(start, text, tone)], ..Line::default() }
}

/// Returns a line with a label and its value.
pub fn detail(label: &str, text: &str, tone: Tone, width: usize) -> Line {
    const TEXT: usize = INDENT + 10;
    let mut line = line(TEXT, text, tone, width);
    line.pieces.insert(0, Piece::new(INDENT, label, Tone::Quiet));
    line
}

/// Adds numbers in columns from a cell on, and returns the cell after them.
pub fn add_columns<'a>(
    pieces: &mut Vec<Piece>,
    start: usize,
    columns: impl IntoIterator<Item = (&'a Column, String)>,
    tone: Tone,
) -> usize {
    let mut start = start;
    for (column, text) in columns {
        if !text.is_empty() {
            let place = start + column.width.saturating_sub(length(&text));
            pieces.push(Piece::new(place, text, tone));
        }
        start += column.width + GAP;
    }
    start
}

/// Returns a speed, or nothing for a connection that does nothing.
pub fn speed(bytes: u64) -> String {
    if bytes == 0 { String::new() } else { format!("{}/s", short(bytes)) }
}

/// Returns a part in percent. Only all of it is 100%.
pub fn percent(done: u64, size: u64) -> String {
    let percent = u128::from(done) * 100 / u128::from(size.max(1));
    let percent = if done >= size { 100 } else { percent.min(99) };
    format!("{percent}%")
}

/// Returns the upload in relation to the size.
pub fn ratio(uploaded: u64, size: u64) -> String {
    let hundredths = u128::from(uploaded) * 100 / u128::from(size.max(1));
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

/// Returns a time with one unit.
pub fn time(time: Duration) -> String {
    let minutes = time.as_secs().div_ceil(60);
    match minutes {
        0..=1 => "1 min".into(),
        2..=90 => format!("{minutes} min"),
        91..=2880 => format!("{} h", minutes.div_ceil(60)),
        _ => format!("{} days", minutes.div_ceil(60 * 24)),
    }
}

/// Returns what a torrent does now.
pub fn state(torrent: &Torrent, now: Duration) -> (String, Tone) {
    let (size, done) = torrent.selection();
    let text = match &torrent.phase {
        Phase::Failed(message) => return (message.clone(), Tone::Wrong),
        Phase::Paused if torrent.is_complete() => "Complete".into(),
        Phase::Paused if torrent.info.is_some() && torrent.place().is_none() => {
            "Not started".into()
        }
        Phase::Paused => "Paused".into(),
        Phase::Opening => "Opening the files".into(),
        Phase::Checking(_) => {
            let count = torrent.info.as_ref().map_or(1, |info| info.layout.count());
            let checked = torrent.checked().unwrap_or(0);
            format!("Checking the files, {}", percent(checked.into(), count.into()))
        }
        Phase::Running if torrent.info.is_none() => {
            return match &torrent.obstacle {
                Some(obstacle) => (obstacle.clone(), Tone::Wrong),
                None => ("Waiting for the names of the files".into(), Tone::Plain),
            };
        }
        Phase::Running if size == 0 => "No file is selected".into(),
        Phase::Running if done >= size => "Seeding".into(),
        Phase::Running => match (size - done).checked_div(torrent.down.get(now)) {
            Some(seconds) => {
                format!("Downloading, {} left", time(Duration::from_secs(seconds)))
            }
            None if torrent.peers.is_empty() => "Searching for peers".into(),
            None => "Waiting for peers".into(),
        },
    };
    (text, Tone::Plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short() {
        assert_eq!(
            [percent(0, 0), percent(1, 3), percent(999_999, 1_000_000)],
            ["100%", "33%", "99%"]
        );
        assert_eq!([ratio(5, 0), ratio(1, 3), ratio(25, 10)], ["5.00", "0.33", "2.50"]);
        assert_eq!([speed(0), speed(500), speed(3_400_000)], ["", "500/s", "3.2M/s"]);
        let times = [5, 61, 5400, 5401, 300_000].map(|seconds| time(Duration::from_secs(seconds)));
        assert_eq!(times, ["1 min", "2 min", "90 min", "2 h", "4 days"]);
    }
}
