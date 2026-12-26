//! The layout of the list, in columns that fill the width of the window.

use std::collections::BTreeMap;

use text_editor_interface::text::{cut, length};
use text_editor_interface::{Binding, Line, Piece, Tone};

/// Space between a key and its command, in cells.
const SPACE: usize = 2;
/// Space between two columns, in cells.
const GAP: usize = 4;

/// The content of the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    /// Each key with the name of its command.
    #[default]
    Names,
    /// The names and the descriptions of the commands, with one key per line.
    Descriptions,
}

/// The next key, and the command that it runs or the number of keys that can follow it.
#[derive(Debug)]
struct Entry {
    key: String,
    name: String,
    help: String,
}

/// Returns the next keys in the order of the list. Longer sequences with the same next key are one
/// entry.
fn entries(next: &[Binding]) -> Vec<Entry> {
    let mut groups: BTreeMap<&str, Vec<&Binding>> = BTreeMap::new();
    for binding in next {
        let key = binding.keys.split(' ').next().unwrap_or_default();
        groups.entry(key).or_default().push(binding);
    }
    let entry = |(key, group): (&str, Vec<&Binding>)| {
        let (name, help) = match group.as_slice() {
            [Binding { keys, command, help }] if keys == key => (command.clone(), help.clone()),
            [_] => ("1 key".into(), String::new()),
            _ => (format!("{} keys", group.len()), String::new()),
        };
        Entry { key: key.to_owned(), name, help }
    };
    let mut entries: Vec<_> = groups.into_iter().map(entry).collect();
    entries.sort_by_cached_key(|entry| place(&entry.key));
    entries
}

/// Returns a value that sorts the keys as which-key in Emacs does: SPC and similar keys, characters,
/// keys with modifiers, and other keys such as `left`. A capital letter follows its small letter.
fn place(key: &str) -> (u8, String, bool) {
    const NAMED: [&str; 5] = ["SPC", "RET", "TAB", "ESC", "DEL"];
    let has_modifier = ["C-", "M-", "S-"].iter().any(|sign| key.starts_with(sign));
    let class = match key {
        _ if NAMED.contains(&key) => 0,
        _ if key.chars().count() == 1 => 1,
        _ if has_modifier => 2,
        _ => 3,
    };
    (class, key.to_lowercase(), key.ends_with(char::is_uppercase))
}

/// A column of the list with the widths of its parts.
#[derive(Clone, Copy, Debug)]
struct Column<'a> {
    entries: &'a [Entry],
    key: usize,
    name: usize,
}

impl<'a> Column<'a> {
    fn new(entries: &'a [Entry]) -> Self {
        let widest = |part: fn(&Entry) -> &str| {
            entries.iter().map(|entry| length(part(entry))).max().unwrap_or_default()
        };
        Self { entries, key: widest(|entry| &entry.key), name: widest(|entry| &entry.name) }
    }

    const fn width(&self) -> usize {
        self.key + SPACE + self.name
    }
}

/// Returns the width of some columns with the space between them.
fn width_of(columns: &[Column<'_>]) -> usize {
    columns.iter().map(|column| column.width() + GAP).sum::<usize>().saturating_sub(GAP)
}

/// Returns the pages of the list. Each one has the same number of lines, which is at most `lines`, with
/// at most `width` cells. A list that fits on one page has as few lines as possible.
pub fn pages(next: &[Binding], style: Style, width: usize, lines: usize) -> Vec<Vec<Line>> {
    let entries = entries(next);
    let mut lines = lines.max(1);
    let columns = |lines: usize| entries.chunks(lines).map(Column::new).collect::<Vec<_>>();
    let mut pages: Vec<Vec<Column<'_>>> = Vec::new();
    match style {
        Style::Names => {
            let fits = |lines: &usize| width_of(&columns(*lines)) <= width;
            lines = (1..lines).find(fits).unwrap_or(lines);
            for column in columns(lines) {
                match pages.last_mut() {
                    Some(page) if width_of(page) + GAP + column.width() <= width => {
                        page.push(column);
                    }
                    _ => pages.push(vec![column]),
                }
            }
        }
        Style::Descriptions => {
            let all = Column::new(&entries);
            pages.extend(entries.chunks(lines).map(|entries| vec![Column { entries, ..all }]));
        }
    }
    let lines = lines.min(entries.len());
    pages.iter().map(|page| write(page, style, width, lines)).collect()
}

/// Returns the lines of a page. Text beyond the width of the window is cut off.
fn write(page: &[Column<'_>], style: Style, width: usize, lines: usize) -> Vec<Line> {
    let mut written = vec![Line::default(); lines];
    let mut start = 0;
    for column in page {
        for (line, Entry { key, name, help }) in written.iter_mut().zip(column.entries) {
            let name_start = start + column.key + SPACE;
            let help_start = name_start + column.name + SPACE;
            let help = if style == Style::Descriptions { help } else { "" };
            let parts = [
                (start, key.as_str(), Tone::Plain),
                (name_start, name, Tone::Quiet),
                (help_start, help, Tone::Quiet),
            ];
            for (cell, text, tone) in parts {
                if let Ok(number) = u16::try_from(cell)
                    && cell < width
                    && !text.is_empty()
                {
                    line.pieces.push(Piece { cell: number, text: cut(text, width - cell), tone });
                }
            }
        }
        start += column.width() + GAP;
    }
    written
}
