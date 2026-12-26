//! The list of the torrents.

use std::time::Duration;

use text_editor_interface::text::{cut, length, short};
use text_editor_interface::{Line, Piece, Tone, keys};

use super::item;
use super::table::{Column, GAP, INDENT, add_columns, detail, line, percent, ratio, speed, state};
use crate::client::Client;
use crate::torrent::Torrent;

/// The keys of the list with their actions.
pub const KEYS: [(&str, &str); 13] = [
    ("a", "add a torrent file"),
    ("m", "add a magnet link"),
    ("RET", "show files, peers and trackers"),
    ("s", "start or pause"),
    ("g", "request more peers"),
    ("c", "check the files on the disk"),
    ("d", "remove from the list"),
    ("D", "remove and delete the files"),
    ("l", "limit the download"),
    ("u", "limit the upload"),
    ("r", "limit the ratio"),
    ("q", "close this list"),
    ("Q", "stop everything"),
];

const COLUMNS: [Column; 6] = [
    Column { head: "Size", width: 5 },
    Column { head: "Done", width: 4 },
    Column { head: "Down", width: 7 },
    Column { head: "Up", width: 7 },
    Column { head: "Ratio", width: 5 },
    Column { head: "Peers", width: 5 },
];
/// The columns that a narrow window leaves out, in this order.
const OPTIONAL: [usize; 4] = [5, 4, 0, 3];
/// The widths of a name, and the smallest one of a state.
const SHORTEST_NAME: usize = 12;
const LONGEST_NAME: usize = 48;
const STATE: usize = 24;

/// Returns the lines for a window with `width` cells.
pub fn lines(client: &Client, now: Duration, width: usize) -> Vec<Line> {
    let torrents: Vec<_> = client.torrents().collect();
    let mut lines = keys::lines(&KEYS, width);
    lines.push(Line::default());
    if torrents.is_empty() {
        lines.push(line(INDENT, "There are no torrents.", Tone::Plain, width));
    } else {
        lines.extend(table(&torrents, now, width));
    }
    lines.push(Line::default());
    lines.extend(summary(client, now, width));
    lines
}

fn table(torrents: &[&Torrent], now: Duration, width: usize) -> Vec<Line> {
    let mut columns: Vec<usize> = (0..COLUMNS.len()).collect();
    let numbers = |columns: &[usize]| {
        columns.iter().map(|column| COLUMNS[*column].width + GAP).sum::<usize>()
    };
    let room = |columns: &[usize]| width.saturating_sub(INDENT + GAP + STATE + numbers(columns));
    for column in OPTIONAL {
        if room(&columns) < SHORTEST_NAME {
            columns.retain(|own| *own != column);
        }
    }
    let longest = torrents.iter().map(|torrent| length(torrent.name())).max().unwrap_or(0);
    let name = longest.min(room(&columns)).clamp(SHORTEST_NAME, LONGEST_NAME);
    let start = INDENT + name + GAP;

    let mut head = vec![Piece::new(INDENT, "Name", Tone::Quiet)];
    let heads = columns.iter().map(|column| (&COLUMNS[*column], COLUMNS[*column].head.to_owned()));
    let end = add_columns(&mut head, start, heads, Tone::Quiet);
    head.push(Piece::new(end, "State", Tone::Quiet));
    let mut lines = vec![Line { pieces: head, ..Line::default() }];
    for torrent in torrents {
        let (size, done) = torrent.selection();
        let is_known = torrent.info.is_some();
        let known = |text: String| if is_known { text } else { String::new() };
        let numbers = [
            known(short(size)),
            known(percent(done, size)),
            speed(torrent.down.get(now)),
            speed(torrent.up.get(now)),
            known(ratio(torrent.uploaded, size)),
            if torrent.is_running() { torrent.peers.len().to_string() } else { String::new() },
        ];
        let mut pieces = vec![Piece::new(INDENT, cut(torrent.name(), name), Tone::Plain)];
        let numbers = columns.iter().map(|column| (&COLUMNS[*column], numbers[*column].clone()));
        let end = add_columns(&mut pieces, start, numbers, Tone::Plain);
        let (state, tone) = state(torrent, now);
        pieces.push(Piece::new(end, cut(&state, width.saturating_sub(end).max(1)), tone));
        lines.push(Line { pieces, item: Some(item(torrent.hash)), strip: None });
    }
    lines
}

/// Returns the speeds of all torrents with the limits of the user.
fn summary(client: &Client, now: Duration, width: usize) -> Vec<Line> {
    let settings = client.settings();
    let total = |rate: fn(&Torrent, Duration) -> u64| {
        short(client.torrents().map(|torrent| rate(torrent, now)).sum())
    };
    let limit = |limit: Option<u64>| match limit {
        Some(limit) => format!("the limit is {}/s", short(limit)),
        None => "without a limit".into(),
    };
    let down = total(|torrent, now| torrent.down.get(now));
    let up = total(|torrent, now| torrent.up.get(now));
    let ratio = match settings.ratio {
        Some(0) => "A torrent stops as soon as it is complete".into(),
        Some(percent) => {
            format!("A complete torrent stops at {}", ratio(percent.into(), 100))
        }
        None => "A complete torrent does not stop".into(),
    };
    let texts = [
        ("Download", format!("{down}/s, {}", limit(settings.down))),
        ("Upload", format!("{up}/s, {}", limit(settings.up))),
        ("Ratio", ratio),
        ("Address", "Others see the IP address of this computer while a torrent runs".into()),
    ];
    texts.iter().map(|(label, text)| detail(label, text, Tone::Plain, width)).collect()
}
