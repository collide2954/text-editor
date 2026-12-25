//! A folder with its files in lines, as the `dired` of Emacs shows it.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use text_editor_protocol::{Folder, Item, ItemKind, Standing};
use text_editor_text::Document;

use crate::colors::Colors;
use crate::differences::Differences;
use crate::path;
use crate::screen::{Row, View, cut, cut_start, length};

/// The cell where the names begin, after the mark.
const NAME: usize = 2;
const GAP: usize = 2;
const SIGNS: usize = 2;
const SIZE: usize = 5;
const DATE: usize = 12;
/// The cells that a name gets before the date goes.
const SHORTEST: usize = 20;
/// Half a year in seconds. After it, `ls` shows the year in place of the time.
const RECENT: i64 = 31_556_952 / 2;

/// How a part of a listing looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Plain,
    /// What is beside the names, and what Git ignores.
    Quiet,
    Folder,
    New,
    Changed,
    Danger,
}

/// A part of a line in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub cell: usize,
    pub text: String,
    pub tone: Tone,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Name,
    Date,
    Size,
}

/// A file or a folder of the listing.
#[derive(Clone, Debug)]
pub struct Line {
    pub path: String,
    /// The number of folders around it that are open in place.
    depth: usize,
    pub item: Item,
    signs: [char; 2],
}

impl Line {
    pub const fn is_folder(&self) -> bool {
        matches!(self.item.kind, ItemKind::Folder | ItemKind::Link { is_folder: true, .. })
    }

    fn is_ignored(&self) -> bool {
        self.signs == IGNORED
    }

    fn indent(&self) -> usize {
        2 * self.depth
    }

    /// The cells of the name with the sign of a folder.
    fn length(&self) -> usize {
        self.indent() + length(&self.item.name) + usize::from(self.is_folder())
    }
}

const NEW: [char; 2] = ['?', '?'];
const IGNORED: [char; 2] = ['!', '!'];

#[derive(Clone, Debug, Default)]
pub struct Listing {
    path: String,
    /// What is in the folder itself and in those that are open in place.
    folders: BTreeMap<String, Vec<Item>>,
    open: BTreeSet<String>,
    pub branch: Option<String>,
    /// What Git says of each path that differs, with `/` between its parts.
    standings: BTreeMap<String, [char; 2]>,
    /// The lines below the one with the path.
    lines: Vec<Line>,
    order: Order,
    hides_ignored: bool,
    is_long: bool,
    now: i64,
}

impl Listing {
    pub fn new(folder: Folder) -> Self {
        let mut listing = Self { path: folder.path.clone(), ..Self::default() };
        listing.receive(folder.path, folder.items);
        listing
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// The name of the folder, which is also the name of the buffer.
    pub fn name(&self) -> &str {
        Some(path::name(&self.path)).filter(|name| !name.is_empty()).unwrap_or(&self.path)
    }

    /// The folder itself and those that are open in place.
    pub fn folders(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.path).chain(&self.open)
    }

    /// Takes what is in the folder itself or in one that is open in place.
    pub fn receive(&mut self, folder: String, items: Vec<Item>) {
        self.now = Timestamp::now().as_second();
        self.folders.insert(folder, items);
        self.arrange();
    }

    pub fn receive_standings(&mut self, branch: Option<String>, standings: Vec<Standing>) {
        self.branch = branch;
        let pair = |Standing { path, signs }| (path, signs);
        self.standings = standings.into_iter().map(pair).collect();
        self.arrange();
    }

    /// Opens a folder in place, before the host has said what is in it.
    pub fn unfold(&mut self, folder: String) {
        self.open.insert(folder);
        self.arrange();
    }

    /// Closes a folder that is open in place, if it is.
    pub fn fold(&mut self, folder: &str) -> bool {
        self.folders.remove(folder);
        let is_open = self.open.remove(folder);
        self.arrange();
        is_open
    }

    pub fn sort(&mut self) {
        self.order = match self.order {
            Order::Name => Order::Date,
            Order::Date => Order::Size,
            Order::Size => Order::Name,
        };
        self.arrange();
    }

    pub const fn order(&self) -> &'static str {
        match self.order {
            Order::Name => "name",
            Order::Date => "date",
            Order::Size => "size",
        }
    }

    /// Hides or shows what Git ignores, and says whether it is hidden.
    pub fn hide_ignored(&mut self) -> bool {
        self.hides_ignored ^= true;
        self.arrange();
        self.hides_ignored
    }

    /// Shows the full line of `ls -l`, or the short one.
    pub const fn show_details(&mut self) {
        self.is_long ^= true;
    }

    /// What a line of the text shows. The first one has the path of the folder.
    pub fn line(&self, line: usize) -> Option<&Line> {
        self.lines.get(line.checked_sub(1)?)
    }

    /// The line of the text with a path.
    pub fn find(&self, path: &str) -> Option<usize> {
        self.lines.iter().position(|line| line.path == path).map(|index| index + 1)
    }

    /// The text with the path and the names, one in each line.
    pub fn text(&self) -> String {
        let mut text = format!("{}:", shown(&self.path));
        for line in &self.lines {
            text.push('\n');
            text.push_str(&shown(&line.item.name));
        }
        text
    }

    /// Puts the files into their order again.
    fn arrange(&mut self) {
        let mut lines = Vec::new();
        self.add(&mut lines, &self.path, "", 0);
        self.lines = lines;
    }

    /// Adds what is in a folder. The place of the folder is the path from the listed one.
    fn add(&self, lines: &mut Vec<Line>, folder: &str, place: &str, depth: usize) {
        let items = self.folders.get(folder).map_or(&[][..], Vec::as_slice);
        let mut own: Vec<_> = items
            .iter()
            .map(|item| Line {
                path: path::join(folder, &item.name),
                depth,
                signs: self.signs(&format!("{place}{}", item.name)),
                item: item.clone(),
            })
            .filter(|line| !(self.hides_ignored && line.is_ignored()))
            .collect();
        own.sort_by(|one, other| {
            let (first, second) = (&one.item, &other.item);
            let wanted = match self.order {
                Order::Name => Ordering::Equal,
                Order::Date => second.changed.cmp(&first.changed),
                Order::Size if one.is_folder() => Ordering::Equal,
                Order::Size => second.size.cmp(&first.size),
            };
            let folders = other.is_folder().cmp(&one.is_folder());
            folders.then(wanted).then_with(|| by_name(&first.name, &second.name))
        });
        for line in own {
            let (path, place) = (line.path.clone(), format!("{place}{}/", line.item.name));
            lines.push(line);
            if self.open.contains(&path) {
                self.add(lines, &path, &place, depth + 1);
            }
        }
    }

    /// The letters of Git for a file, or for all that is in a folder.
    fn signs(&self, place: &str) -> [char; 2] {
        if self.standings.is_empty() {
            return [' '; 2];
        }
        let own =
            std::iter::once(place).chain(place.rmatch_indices('/').map(|(at, _)| &place[..at]));
        let own = own.chain([""]).find_map(|around| {
            let signs = *self.standings.get(around)?;
            (around == place || signs == NEW || signs == IGNORED).then_some(signs)
        });
        if let Some(signs) = own {
            return signs;
        }
        let start = format!("{place}/");
        let inside = self.standings.range(start.clone()..);
        let inside = inside.take_while(|(path, _)| path.starts_with(&start));
        let mut found = [' '; 2];
        for (_, signs) in inside {
            match *signs {
                NEW if found[1] == ' ' => found[1] = '?',
                NEW | IGNORED => {}
                signs if signs.contains(&'U') => return ['U'; 2],
                [staged, other] => {
                    found[0] = if staged == ' ' { found[0] } else { 'M' };
                    found[1] = if other == ' ' { found[1] } else { 'M' };
                }
            }
        }
        found
    }

    /// The cells that the names get in a window with this many.
    pub fn room(&self, width: usize) -> usize {
        let layout = self.layout(width);
        layout.name_end - layout.name
    }

    fn layout(&self, width: usize) -> Layout {
        let longest = self.lines.iter().map(Line::length).max().unwrap_or_default();
        let has_signs = self.branch.is_some();
        let signs = if has_signs { SIGNS + 1 } else { 0 };
        if self.is_long {
            let widest = |part: fn(&Item) -> usize| {
                self.lines.iter().map(|line| part(&line.item)).max().unwrap_or_default()
            };
            let links = widest(|item| length(&item.links.to_string()));
            let owner = widest(|item| length(&item.owner));
            let group = widest(|item| length(&item.group));
            let size = widest(|item| length(&item.size.to_string()));
            let mode = NAME + 11;
            let owner_start = mode + links + 1;
            let group_start = owner_start + if owner == 0 { 0 } else { owner + 1 };
            let size_end = group_start + if group == 0 { 0 } else { group + 1 } + size;
            let signs_start = size_end + 1 + DATE + 1;
            let name = signs_start + signs;
            return Layout {
                name,
                name_end: width.max(name + 1),
                links_end: mode + links,
                owner: owner_start,
                group: group_start,
                size_end,
                date: Some(size_end + 1),
                signs: signs_start,
                has_signs,
                rest: name,
            };
        }
        let details = |date| GAP + signs + SIZE + if date { GAP + DATE } else { 0 };
        let fits = |date| NAME + longest.min(SHORTEST) + details(date) <= width;
        let has_date = fits(true);
        let most = width.saturating_sub(NAME + if fits(false) { details(has_date) } else { 0 });
        let name_end = NAME + longest.clamp(1, most.max(1));
        let signs_start = name_end + GAP;
        let size_end = signs_start + signs + SIZE;
        let date = has_date.then_some(size_end + GAP);
        Layout {
            name: NAME,
            name_end,
            signs: signs_start,
            has_signs,
            size_end,
            date,
            rest: date.map_or(size_end, |date| date + DATE) + GAP,
            ..Layout::default()
        }
    }

    /// The cell where the text of a line starts.
    pub fn start(&self, line: usize, width: usize) -> usize {
        self.line(line).map_or(NAME, |line| self.layout(width).name + line.indent())
    }

    /// The rows for some lines of the text in a window with this many cells.
    pub fn rows(
        &self,
        view: &View,
        lines: Range<usize>,
        document: &Document,
        width: usize,
    ) -> Vec<Row> {
        let layout = self.layout(width);
        let rows = view.rows(lines, document, &Colors::default(), &[], &Differences::default());
        let decorate = |mut row: Row| {
            let number = row.line - 1;
            let start = self.line(number).map_or(NAME, |line| layout.name + line.indent());
            row.pieces = if let Some(line) = self.line(number) {
                self.pieces(line, &row.text(), &layout, width)
            } else {
                let path = document.text().line(number).unwrap_or_default();
                let text = cut_start(&path, width.saturating_sub(NAME));
                vec![Piece { cell: NAME, text, tone: Tone::Plain }]
            };
            row.parts.clear();
            row.fringe.is_cut = [false; 2];
            let last = width.saturating_sub(1);
            row.cursors = row.cursors.iter().map(|cell| (cell + start).min(last)).collect();
            let moved = |cells: &Range<usize>| cells.start + start..(cells.end + start).min(width);
            row.selected = row.selected.iter().map(moved).collect();
            row
        };
        rows.into_iter().map(decorate).collect()
    }

    fn pieces(&self, line: &Line, name: &str, layout: &Layout, width: usize) -> Vec<Piece> {
        let Line { item, signs, .. } = line;
        let mut pieces = Vec::new();
        let mut put = |cell: usize, text: String, tone| {
            let text = cut(&text, width.saturating_sub(cell));
            if !text.trim().is_empty() {
                pieces.push(Piece { cell, text, tone });
            }
        };
        let right = |end: usize, text: String, put: &mut dyn FnMut(usize, String, Tone)| {
            put(end.saturating_sub(length(&text)), text, Tone::Quiet);
        };
        let tone = match (line.is_ignored(), line.is_folder()) {
            (true, _) => Tone::Quiet,
            (_, true) => Tone::Folder,
            _ => Tone::Plain,
        };
        let start = layout.name + line.indent();
        let slash = usize::from(line.is_folder());
        let name = cut(name, layout.name_end.saturating_sub(start + slash));
        let end = start + length(&name);
        if self.is_long {
            put(NAME, item.mode.clone(), Tone::Quiet);
            right(layout.links_end, item.links.to_string(), &mut put);
            put(layout.owner, item.owner.clone(), Tone::Quiet);
            put(layout.group, item.group.clone(), Tone::Quiet);
            right(layout.size_end, item.size.to_string(), &mut put);
        } else if !line.is_folder() {
            right(layout.size_end, short(item.size), &mut put);
        }
        if let (Some(cell), Some(changed)) = (layout.date, item.changed) {
            put(cell, date(changed, self.now, &TimeZone::system()), Tone::Quiet);
        }
        if layout.has_signs && !line.is_ignored() {
            for (index, sign) in signs.iter().enumerate() {
                put(layout.signs + index, sign.to_string(), sign_tone(*sign));
            }
        }
        put(start, name, tone);
        if slash > 0 {
            put(end, "/".into(), tone);
        }
        if let ItemKind::Link { target, .. } = &item.kind {
            let cell = if self.is_long { end + slash + 1 } else { layout.rest };
            put(cell, format!("-> {}", shown(target)), Tone::Quiet);
        }
        pieces.sort_by_key(|piece| piece.cell);
        pieces
    }
}

/// The cells where the parts of all lines stand.
#[derive(Clone, Copy, Debug, Default)]
struct Layout {
    name: usize,
    name_end: usize,
    links_end: usize,
    owner: usize,
    group: usize,
    size_end: usize,
    date: Option<usize>,
    signs: usize,
    has_signs: bool,
    /// The cell after all parts of a short line.
    rest: usize,
}

const fn sign_tone(sign: char) -> Tone {
    match sign {
        '?' | 'A' => Tone::New,
        'D' | 'U' => Tone::Danger,
        _ => Tone::Changed,
    }
}

/// A name in one line.
pub fn shown(name: &str) -> String {
    name.replace('\n', "\\n")
}

/// Compares two names without their capitals, and the numbers in them by their value.
fn by_name(one: &str, other: &str) -> Ordering {
    let (mut first, mut second) = (one, other);
    loop {
        let (Some(left), Some(right)) = (first.chars().next(), second.chars().next()) else {
            return first.len().cmp(&second.len()).then_with(|| one.cmp(other));
        };
        let ordering = if left.is_ascii_digit() && right.is_ascii_digit() {
            let (left, right) = (digits(&mut first), digits(&mut second));
            left.len().cmp(&right.len()).then(left.cmp(right))
        } else {
            first = &first[left.len_utf8()..];
            second = &second[right.len_utf8()..];
            left.to_lowercase().cmp(right.to_lowercase())
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
}

/// Takes the number at the start of a text, without the zeros before it.
fn digits<'a>(text: &mut &'a str) -> &'a str {
    let end = text.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(text.len());
    let (number, rest) = text.split_at(end);
    *text = rest;
    number.trim_start_matches('0')
}

/// A number of bytes in at most five letters, as `ls -h` writes it.
fn short(size: u64) -> String {
    if size < 1024 {
        return size.to_string();
    }
    let mut tenths = u128::from(size) * 10;
    let mut unit = "";
    for next in ["k", "M", "G", "T", "P", "E"] {
        if tenths < 10_240 {
            break;
        }
        tenths = (tenths + 512) / 1024;
        unit = next;
    }
    if tenths < 100 {
        format!("{}.{}{unit}", tenths / 10, tenths % 10)
    } else {
        format!("{}{unit}", (tenths + 5) / 10)
    }
}

/// A time as `ls -l` writes it: with the hour when it was in the last half year, or with the year.
fn date(seconds: i64, now: i64, zone: &TimeZone) -> String {
    let Ok(time) = Timestamp::from_second(seconds) else { return String::new() };
    let is_recent = (now - RECENT..=now).contains(&seconds);
    let form = if is_recent { "%b %e %H:%M" } else { "%b %e  %Y" };
    zone.to_datetime(time).strftime(form).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_have_their_numbers_in_order() {
        let mut names = ["b10", "B9", "a", ".x", "b09", "b9a", "10", "9", "\u{c4}", "b"];
        names.sort_by(|one, other| by_name(one, other));
        assert_eq!(names, [".x", "9", "10", "a", "b", "B9", "b09", "b9a", "b10", "\u{c4}"]);
    }

    #[test]
    fn a_size_is_short() {
        for (size, text) in [
            (0, "0"),
            (1023, "1023"),
            (1024, "1.0k"),
            (10_188, "9.9k"),
            (10_239, "10k"),
            (1_048_000, "1023k"),
            (1_048_576, "1.0M"),
            (5_000_000_000, "4.7G"),
            (u64::MAX, "16E"),
        ] {
            assert_eq!(short(size), text, "{size}");
        }
    }

    #[test]
    fn a_date_has_the_time_or_the_year() {
        let now = 1_800_000_000;
        let date = |seconds| date(seconds, now, &TimeZone::UTC);
        assert_eq!(date(now), "Jan 15 08:00");
        assert_eq!(date(now - 10 * 86_400), "Jan  5 08:00");
        assert_eq!(date(now - 200 * 86_400), "Jun 29  2026");
        assert_eq!(date(now + 60), "Jan 15  2027");
    }
}
