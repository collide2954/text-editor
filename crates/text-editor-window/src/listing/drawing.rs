use std::ops::Range;
use std::slice;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use text_editor_protocol::{Item, ItemKind};
use text_editor_text::{Document, Text};

use super::{End, FLAG, Icon, Line, Listing, Piece, RowIcon, Tone, shown};
use crate::colors::Colors;
use crate::differences::Differences;
use crate::screen::{Row, View, cut, cut_start, length};

/// The cell where the names start, after the mark.
const NAME: usize = 2;
const GAP: usize = 2;
/// The cells of an icon with the space after it.
const ICON: usize = 3;
/// The text before the result of a plan.
const ARROW: &str = "\u{2192} ";
const SIGNS: usize = 2;
const SIZE: usize = 5;
const DATE: usize = 12;
/// Minimum width in cells that the date must leave for the names. Otherwise, the date is hidden.
const SHORTEST: usize = 20;
/// Half a year in seconds. For an older file, `ls` shows the year instead of the time.
const RECENT: i64 = 31_556_952 / 2;

impl Listing {
    /// Returns the width of the names in a window of this width, both in cells.
    pub fn room(&self, width: usize) -> usize {
        let layout = self.layout(width);
        layout.name_end - layout.name
    }

    fn layout(&self, width: usize) -> Layout {
        let around = |line: &Line| line.indent() + usize::from(line.is_folder());
        let own = self.lines.iter().map(|line| around(line) + length(&line.item.name));
        let typed = self.typed.iter().flatten().zip(&self.lines);
        let typed = typed.map(|(name, line)| around(line) + length(name));
        let longest = own.chain(typed).max().unwrap_or_default();
        let has_signs = self.branch.is_some();
        let signs = if has_signs { SIGNS + 1 } else { 0 };
        let icon = if self.has_icons { ICON } else { 0 };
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
            let name = signs_start + signs + icon;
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
        let name = NAME + icon;
        let fits = |date| name + longest.min(SHORTEST) + details(date) <= width;
        let has_date = fits(true);
        let most = width.saturating_sub(name + if fits(false) { details(has_date) } else { 0 });
        let name_end = name + longest.clamp(1, most.max(1));
        let signs_start = name_end + GAP;
        let size_end = signs_start + signs + SIZE;
        let date = has_date.then_some(size_end + GAP);
        Layout {
            name,
            name_end,
            signs: signs_start,
            has_signs,
            size_end,
            date,
            rest: date.map_or(size_end, |date| date + DATE) + GAP,
            ..Layout::default()
        }
    }

    /// Returns the view of the text on a line, and the cell where this view starts. `view` is that
    /// of the names, and `width` is the width of the window in cells.
    pub fn view_of(&self, view: &View, line: usize, width: usize) -> (View, usize) {
        self.view_in(&self.layout(width), view, line, width)
    }

    /// The path in the first line is as wide as the window, and does not scroll with the names. If
    /// it is too long, its end is visible. While the renames are shown, an edited name is at the end
    /// of the new path.
    fn view_in(&self, layout: &Layout, view: &View, line: usize, width: usize) -> (View, usize) {
        let Some(file) = self.line(line) else {
            let room = width.saturating_sub(NAME);
            let left = length(&self.first_line()).saturating_sub(room);
            return (View { left, cells: room + 1, ..*view }, NAME);
        };
        let typed = self.typed.as_ref().and_then(|typed| typed.get(line - 1));
        if let (Some(End::At(path)), Some(name)) = (self.end(file), typed) {
            let end = self.end_cell(file, layout) + length(ARROW) + length(&shown(path));
            let start = end.saturating_sub(length(name));
            return (View { left: 0, cells: width.saturating_sub(start), ..*view }, start);
        }
        (*view, layout.name + file.indent())
    }

    /// Returns the rows for a range of lines in a window of this width, in cells.
    pub fn rows(
        &self,
        view: &View,
        lines: Range<usize>,
        document: &Document,
        width: usize,
    ) -> Vec<Row> {
        let layout = self.layout(width);
        let (colors, differences) = (Colors::default(), Differences::default());
        let row = |number: usize| {
            let (view, start) = self.view_in(&layout, view, number, width);
            let rows = view.rows(number..number + 1, document, &colors, &[], &differences);
            let mut row = rows.into_iter().next()?;
            row.pieces = if let Some(line) = self.line(number) {
                row.icon = self.icon(line, &layout, width);
                self.pieces(line, &row.text(), &layout, width)
            } else {
                let text = cut_start(&self.first_line(), width.saturating_sub(NAME));
                vec![Piece { cell: NAME, text, tone: Tone::Plain }]
            };
            row.parts.clear();
            row.fringe.is_cut = [false; 2];
            let last = width.saturating_sub(1);
            row.cursors = row.cursors.iter().map(|cell| (cell + start).min(last)).collect();
            let moved = |cells: &Range<usize>| cells.start + start..(cells.end + start).min(width);
            row.selected = row.selected.iter().map(moved).collect();
            Some(row)
        };
        lines.map_while(row).collect()
    }

    /// Adds the matches of a search to the rows of a window of this width. `current` is the index of
    /// the match at the cursor.
    pub fn mark_found(
        &self,
        view: &View,
        rows: &mut [Row],
        text: &Text,
        matches: &[Range<usize>],
        current: Option<usize>,
        width: usize,
    ) {
        let layout = self.layout(width);
        for row in rows {
            let (view, start) = self.view_in(&layout, view, row.line - 1, width);
            view.mark_found(slice::from_mut(row), text, matches, current);
            for found in &mut row.found {
                found.cells = found.cells.start + start..(found.cells.end + start).min(width);
            }
        }
    }

    /// Returns the result of the shown plan for a file.
    fn end(&self, line: &Line) -> Option<&End> {
        self.plan.as_ref()?.ends.get(&line.path)
    }

    /// Returns the cell where the result of a plan starts.
    fn end_cell(&self, line: &Line, layout: &Layout) -> usize {
        if !self.is_long {
            return layout.signs;
        }
        let slash = usize::from(line.is_folder());
        let start = layout.name + line.indent();
        let room = layout.name_end.saturating_sub(start + slash);
        start + length(&cut(&shown(&line.item.name), room)) + slash + 1
    }

    fn icon(&self, line: &Line, layout: &Layout, width: usize) -> Option<RowIcon> {
        let cell = (layout.name + line.indent()).saturating_sub(ICON);
        let is_shown = self.has_icons && cell + ICON <= width;
        let icon = || RowIcon { cell, icon: Icon::of(line), is_ignored: line.is_ignored() };
        is_shown.then(icon)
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
        let own = shown(&item.name);
        let becomes = self.end(line);
        let name = if becomes.is_some() { &own } else { name };
        let mark = self.marks.get(&line.path);
        let is_new = self.typed.is_some() && *name != own;
        let tone = match mark {
            Some(&FLAG) => Tone::Danger,
            Some(_) => Tone::Changed,
            None if is_new => Tone::Changed,
            None if line.is_ignored() => Tone::Quiet,
            None if line.is_folder() => Tone::Folder,
            None => Tone::Plain,
        };
        if let Some(mark) = mark {
            put(0, mark.to_string(), tone);
        }
        let start = layout.name + line.indent();
        let slash = usize::from(line.is_folder());
        let name = cut(name, layout.name_end.saturating_sub(start + slash));
        let end = start + length(&name);
        put(start, name, tone);
        if slash > 0 {
            put(end, "/".into(), tone);
        }
        let end = end + slash + 1;
        if let Some(becomes) = becomes {
            let (text, tone) = match becomes {
                End::At(place) => (shown(place), Tone::Changed),
                End::InBin => ("recycle bin".into(), Tone::Danger),
            };
            put(self.end_cell(line, layout), format!("{ARROW}{text}"), tone);
        } else if let ItemKind::Link { target, .. } = &item.kind {
            let cell = if self.is_long { end } else { layout.rest };
            put(cell, format!("-> {}", shown(target)), Tone::Quiet);
        }
        let has_details = becomes.is_none() || self.is_long;
        if self.is_long {
            put(NAME, item.mode.clone(), Tone::Quiet);
            right(layout.links_end, item.links.to_string(), &mut put);
            put(layout.owner, item.owner.clone(), Tone::Quiet);
            put(layout.group, item.group.clone(), Tone::Quiet);
            right(layout.size_end, item.size.to_string(), &mut put);
        } else if has_details && !line.is_folder() {
            right(layout.size_end, short(item.size), &mut put);
        }
        if let (Some(cell), Some(changed)) = (layout.date, item.changed.filter(|_| has_details)) {
            put(cell, date(changed, self.now, &TimeZone::system()), Tone::Quiet);
        }
        if layout.has_signs && has_details && !line.is_ignored() {
            for (index, sign) in signs.iter().enumerate() {
                put(layout.signs + index, sign.to_string(), sign_tone(*sign));
            }
        }
        pieces.sort_by_key(|piece| piece.cell);
        pieces
    }
}

/// The cells where the columns of the listing start or end.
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
    /// The cell after all columns of the short form.
    rest: usize,
}

const fn sign_tone(sign: char) -> Tone {
    match sign {
        '?' | 'A' => Tone::New,
        'D' | 'U' => Tone::Danger,
        _ => Tone::Changed,
    }
}

/// Formats a number of bytes in at most five characters, like `ls -h`.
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

/// Formats a time like `ls -l`, with the time of day if it is in the last half year, or else with
/// the year.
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
