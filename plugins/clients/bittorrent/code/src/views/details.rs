//! The view of one torrent with its files, trackers and peers.

use std::time::Duration;

use text_editor_interface::text::{cut, plain_name, short};
use text_editor_interface::{Line, Piece, Tone, keys, skeleton};
use url::Position;

use super::table::{
    Column, GAP, INDENT, add_columns, detail, line, percent, ratio, speed, state, time,
};
use crate::announce::Tracker;
use crate::metainfo::Info;
use crate::peer::Stage;
use crate::torrent::{Phase, Torrent};

/// The keys of the view with their actions.
pub const KEYS: [(&str, &str); 9] = [
    ("RET", "select a file or leave it out"),
    ("t", "select all files or none"),
    ("s", "start or pause"),
    ("g", "request more peers"),
    ("c", "check the files on the disk"),
    ("d", "remove from the list"),
    ("D", "remove and delete the files"),
    ("q", "close this view"),
    ("Q", "stop everything"),
];

const FILE: [Column; 3] = [
    Column { head: "Get", width: 3 },
    Column { head: "Size", width: 5 },
    Column { head: "Done", width: 4 },
];
const PEER: [Column; 3] = [
    Column { head: "Done", width: 4 },
    Column { head: "Down", width: 7 },
    Column { head: "Up", width: 7 },
];
/// The maximum number of files in the view.
const MOST_FILES: usize = 5000;
/// The width of the name of a file that is not known yet.
const NAME: usize = 40;
/// The width of the name of a program.
const PROGRAM: usize = 24;

/// Returns the lines for a window with `width` cells.
pub fn lines(torrent: &Torrent, now: Duration, width: usize) -> Vec<Line> {
    let mut lines = keys::lines(&KEYS, width);
    lines.push(Line::default());
    lines.push(line(INDENT, torrent.name(), Tone::Plain, width));
    lines.extend(summary(torrent, now, width));
    if let Some(info) = &torrent.info {
        lines.push(Line::default());
        lines.extend(files(torrent, info, width));
    } else if is_waiting(torrent) {
        lines.push(Line::default());
        lines.extend(waiting_files(width));
    }
    lines.push(Line::default());
    lines.extend(trackers(torrent, now, width));
    lines.push(Line::default());
    lines.extend(peers(torrent, now, width));
    lines
}

/// Whether the names and sizes of the files come from other peers now.
fn is_waiting(torrent: &Torrent) -> bool {
    let is_running = matches!(torrent.phase, Phase::Running);
    torrent.info.is_none() && is_running && torrent.obstacle.is_none()
}

/// Returns the lines in place of the files.
fn waiting_files(width: usize) -> Vec<Line> {
    let mut start = INDENT;
    let mut columns: Vec<_> = FILE
        .iter()
        .map(|column| {
            let own = (start, column.width);
            start += column.width + GAP;
            own
        })
        .collect();
    columns.push((start, NAME.min(width.saturating_sub(start))));
    let mut lines = vec![head(&FILE, INDENT, "File")];
    lines.extend(skeleton::lines(&columns, skeleton::ROWS));
    lines
}

fn summary(torrent: &Torrent, now: Duration, width: usize) -> Vec<Line> {
    let (size, done) = torrent.selection();
    let (state, tone) = state(torrent, now);
    let mut lines = vec![detail("State", &state, tone, width)];
    if is_waiting(torrent) {
        let bar = " ".repeat("1023M, 100% done".len());
        lines.push(detail("Size", &bar, Tone::Pending, width));
    }
    let mut add = |label, text: String| lines.push(detail(label, &text, Tone::Plain, width));
    if torrent.info.is_some() {
        add("Size", format!("{}, {} done", short(size), percent(done, size)));
    }
    let rate = |bytes| format!("{}/s", short(bytes));
    let (down, up) = (torrent.down.get(now), torrent.up.get(now));
    // These bytes arrive at any time, and a line of their own would move the ones below.
    let wasted = match torrent.wasted {
        0 => String::new(),
        wasted => format!(", {} of it damaged or twice", short(wasted)),
    };
    add("Download", format!("{}, {} in total{wasted}", rate(down), short(torrent.downloaded)));
    let part = ratio(torrent.uploaded, size);
    let part = if size > 0 { format!(", ratio {part}") } else { String::new() };
    add("Upload", format!("{}, {} in total{part}", rate(up), short(torrent.uploaded)));
    if let Some(place) = torrent.place() {
        add("Place", format!("{place} in the downloads folder"));
    }
    if torrent.is_private() {
        add("Private", "Only the trackers name peers".into());
    }
    add("Hash", torrent.hash.to_string());
    lines
}

/// Returns a line with the heads of columns before and after another string.
fn head(columns: &[Column], start: usize, last: &str) -> Line {
    let mut pieces = Vec::new();
    let heads = columns.iter().map(|column| (column, column.head.to_owned()));
    let end = add_columns(&mut pieces, start, heads, Tone::Quiet);
    if !last.is_empty() {
        pieces.push(Piece::new(end, last, Tone::Quiet));
    }
    Line { pieces, ..Line::default() }
}

fn files(torrent: &Torrent, info: &Info, width: usize) -> Vec<Line> {
    let mut lines = vec![head(&FILE, INDENT, "File")];
    let files = info.files.iter().enumerate().filter(|(_, file)| !file.is_ignored);
    for (index, file) in files.clone().take(MOST_FILES) {
        let is_skipped = torrent.skipped.contains(&index);
        let tone = if is_skipped { Tone::Quiet } else { Tone::Plain };
        let numbers = [
            if is_skipped { "no".to_owned() } else { "yes".to_owned() },
            short(file.size),
            percent(torrent.progress_of(index), file.size),
        ];
        let mut pieces = Vec::new();
        let end = add_columns(&mut pieces, INDENT, FILE.iter().zip(numbers), tone);
        let path = file.path.iter().map(|name| plain_name(name)).collect::<Vec<_>>().join("/");
        pieces.push(Piece::new(end, cut(&path, width.saturating_sub(end).max(1)), tone));
        lines.push(Line { pieces, item: Some(index as u64), strip: None });
    }
    let more = files.count().saturating_sub(MOST_FILES);
    if more > 0 {
        lines.push(line(INDENT, &format!("{more} more files"), Tone::Quiet, width));
    }
    lines
}

fn trackers(torrent: &Torrent, now: Duration, width: usize) -> Vec<Line> {
    let mut lines = vec![line(INDENT, "Tracker", Tone::Quiet, width)];
    for tracker in torrent.trackers.all() {
        // The rest of the address can contain a password of the user.
        let host = &tracker.url[Position::BeforeHost..Position::AfterPort];
        let address = format!("{}://{host}", tracker.url.scheme());
        let (text, tone) = status(tracker, torrent.is_running(), now);
        lines.push(line(INDENT, &address, Tone::Plain, width));
        lines.push(line(2 * INDENT, &text, tone, width));
    }
    for address in torrent.trackers.unknown() {
        lines.push(line(INDENT, &plain_name(address), Tone::Quiet, width));
        lines.push(line(2 * INDENT, "Not supported", Tone::Quiet, width));
    }
    if lines.len() == 1 {
        lines.push(line(INDENT, "None", Tone::Quiet, width));
    }
    lines
}

/// Returns what a tracker has answered.
fn status(tracker: &Tracker, is_running: bool, now: Duration) -> (String, Tone) {
    let mut parts = Vec::new();
    let mut tone = Tone::Quiet;
    if let Some(message) = &tracker.message {
        parts.push(plain_name(message));
        tone = Tone::Wrong;
    }
    if let Some(seeds) = tracker.seeds {
        parts.push(format!("{seeds} complete"));
    }
    if let Some(leechers) = tracker.leechers {
        parts.push(format!("{leechers} incomplete"));
    }
    if tracker.is_busy() {
        parts.push("waiting for the answer".into());
    } else if let Some(next) = tracker.next().filter(|_| is_running) {
        parts.push(format!("next request in {}", time(next.saturating_sub(now))));
    }
    if parts.is_empty() {
        parts.push("Not used yet".into());
    }
    (parts.join(", "), tone)
}

fn peers(torrent: &Torrent, now: Duration, width: usize) -> Vec<Line> {
    let ready = torrent.peers.values().filter(|peer| peer.stage == Stage::Ready);
    let mut rows: Vec<_> = ready.map(|peer| (peer.address.to_string(), peer)).collect();
    rows.sort_by(|(one, _), (other, _)| one.cmp(other));
    let mut lines = vec![head(&PEER, INDENT, "Peer")];
    for (address, peer) in &rows {
        let count = torrent.info.as_ref().map(|info| info.layout.count());
        let done = peer.bits.as_ref().zip(count);
        let done = done.map_or_default(|(bits, count)| percent(bits.set().into(), count.into()));
        let numbers = [done, speed(peer.down.get(now)), speed(peer.up.get(now))];
        let mut pieces = Vec::new();
        let end = add_columns(&mut pieces, INDENT, PEER.iter().zip(numbers), Tone::Plain);
        let program = peer.client.as_deref().map_or_default(plain_name);
        let program = cut(&program, PROGRAM);
        let text =
            if program.is_empty() { address.clone() } else { format!("{address}  {program}") };
        pieces.push(Piece::new(end, cut(&text, width.saturating_sub(end).max(1)), Tone::Plain));
        lines.push(Line { pieces, ..Line::default() });
    }
    if rows.is_empty() {
        lines.push(line(INDENT, "None", Tone::Quiet, width));
    }
    lines
}
