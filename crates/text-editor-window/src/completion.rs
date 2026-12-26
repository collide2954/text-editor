use std::ops::Range;

use text_editor_protocol::Entry;
use text_editor_text::{Change, Side, Text};

use crate::screen::{cut, length};

/// Maximum number of visible rows in the list.
const ROWS: usize = 10;
/// Maximum width of a label, and of the detail beside it, in cells.
const PART: usize = 40;
/// Number of completions that determine the width of the list. They are always the first ones, so
/// that the width does not change while the list scrolls.
const MEASURED: usize = 100;

/// The completions at the cursor.
#[derive(Clone, Debug)]
pub struct List {
    /// The ID of the list on the host.
    pub id: u64,
    /// The start of the typed prefix.
    pub start: usize,
    entries: Vec<Entry>,
    /// The filter texts of the completions in lowercase, computed once instead of after each key.
    small: Vec<String>,
    /// The indexes of the completions that match, with the best match first.
    matching: Vec<usize>,
    chosen: usize,
    top: usize,
}

/// The visible part of the completion list, with its position in rows and cells of the text area.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListPane {
    pub row: usize,
    /// Whether the list is above the row of the cursor.
    pub is_above: bool,
    pub cell: usize,
    pub width: usize,
    /// The label and the detail of each visible completion.
    pub entries: Vec<(String, String)>,
    pub chosen: usize,
}

impl List {
    pub fn new(id: u64, start: usize, entries: Vec<Entry>) -> Self {
        let small = entries.iter().map(|entry| entry.filter.to_lowercase()).collect();
        Self { id, start, entries, small, matching: Vec::new(), chosen: 0, top: 0 }
    }

    pub fn follow(&mut self, change: &Change) {
        self.start = change.map(self.start, Side::Before);
        for entry in &mut self.entries {
            let Range { start, end } = entry.range;
            entry.range = change.map(start, Side::Before)..change.map(end, Side::After);
        }
    }

    /// Finds and sorts the completions that match the text before the cursor, selects the best one,
    /// and returns whether there is one.
    pub fn filter(&mut self, text: &Text, cursor: usize) -> bool {
        let mut typed = Typed::default();
        let mut found = Vec::with_capacity(self.entries.len());
        for (index, (entry, small)) in self.entries.iter().zip(&self.small).enumerate() {
            let start = entry.range.start;
            if start > cursor || cursor > text.len() {
                continue;
            }
            if typed.start != Some(start) {
                typed = Typed::new(start, text.slice(start..cursor));
            }
            found.extend(typed.rank(&entry.filter, small).map(|rank| (rank, index)));
        }
        found.sort_by_key(|(rank, _)| *rank);
        self.matching = found.into_iter().map(|(_, index)| index).collect();
        (self.chosen, self.top) = (0, 0);
        !self.matching.is_empty()
    }

    /// Selects the next or the previous completion, and wraps around at the ends.
    pub fn choose(&mut self, forward: bool) {
        let count = self.matching.len().max(1);
        self.chosen = (self.chosen + if forward { 1 } else { count - 1 }) % count;
    }

    /// Selects the completion in a visible row, and returns whether there is one.
    pub fn choose_row(&mut self, row: usize) -> bool {
        let is_there = self.top + row < self.matching.len();
        if is_there {
            self.chosen = self.top + row;
        }
        is_there
    }

    /// Selects the completion that was selected in an older list, unless that was its best match.
    /// Otherwise, or if this list does not contain the completion, the best match stays selected.
    pub fn keep_choice(&mut self, old: &Self) {
        let Some((_, wanted)) = old.chosen().filter(|_| old.chosen > 0) else { return };
        let same = |entry: &Entry| (&entry.label, &entry.detail) == (&wanted.label, &wanted.detail);
        let place = self.matching.iter().position(|&index| same(&self.entries[index]));
        self.chosen = place.unwrap_or_default();
    }

    /// Returns the selected completion and its index in the list on the host.
    pub fn chosen(&self) -> Option<(usize, &Entry)> {
        let index = *self.matching.get(self.chosen)?;
        Some((index, self.entries.get(index)?))
    }

    /// Positions the list below the row of the cursor, or above it if there is more room. Returns
    /// `None` if nothing matches or no row is free.
    pub fn pane(&mut self, cursor: (usize, usize), rows: usize, cells: usize) -> Option<ListPane> {
        let (above, cell) = cursor;
        let below = rows.saturating_sub(above + 1);
        let wanted = self.matching.len().min(ROWS);
        let is_above = below < wanted && below < above;
        let (row, count) = if is_above {
            (above - wanted.min(above), wanted.min(above))
        } else {
            (above + 1, wanted.min(below))
        };
        if count == 0 {
            return None;
        }
        self.top = self.top.clamp((self.chosen + 1).saturating_sub(count), self.chosen);

        let entries = self.matching.iter().filter_map(|&index| self.entries.get(index));
        let measured = entries.clone().take(MEASURED);
        let (label, detail) = measured.fold((0, 0), |(label, detail), entry| {
            (label.max(length(&entry.label)), detail.max(length(&entry.detail)))
        });
        let gap = if detail == 0 { 0 } else { 2 };
        let width = (label.min(PART) + gap + detail.min(PART)).min(cells).max(1);
        let entries = entries.skip(self.top).take(count).map(|entry| {
            let label = cut(&entry.label, width);
            let left = width.saturating_sub(length(&label) + 2);
            (label, cut(&entry.detail, left))
        });
        Some(ListPane {
            row,
            is_above,
            cell: cell.min(cells - width),
            width,
            entries: entries.collect(),
            chosen: self.chosen - self.top,
        })
    }
}

/// The typed prefix, prepared for the comparison with many names.
#[derive(Default)]
struct Typed {
    start: Option<usize>,
    text: String,
    small: String,
}

impl Typed {
    fn new(start: usize, text: String) -> Self {
        Self { start: Some(start), small: text.to_lowercase(), text }
    }

    /// Returns the rank of a name, or `None` if it does not match. The rank is 0 if the name starts
    /// with the typed prefix, 1 if it does so in a different case, and 2 if it contains the typed
    /// characters in their order, in any case.
    fn rank(&self, name: &str, small: &str) -> Option<u8> {
        if name.starts_with(&self.text) {
            return Some(0);
        }
        if small.starts_with(&self.small) {
            return Some(1);
        }
        let mut rest = small.chars();
        self.small.chars().all(|letter| rest.any(|other| other == letter)).then_some(2)
    }
}

/// The tab stops of an accepted completion.
#[derive(Clone, Debug)]
pub struct Places {
    list: Vec<Range<usize>>,
    at: usize,
}

impl Places {
    pub const fn new(list: Vec<Range<usize>>) -> Self {
        Self { list, at: 0 }
    }

    pub fn current(&self) -> Range<usize> {
        self.list.get(self.at).cloned().unwrap_or_default()
    }

    /// Moves to the next or the previous tab stop, and returns whether there is one.
    pub const fn step(&mut self, forward: bool) -> bool {
        let is_there = if forward { self.at + 1 < self.list.len() } else { self.at > 0 };
        if is_there {
            self.at = if forward { self.at + 1 } else { self.at - 1 };
        }
        is_there
    }

    /// Updates the tab stops after a change. The current one grows with the text that is inserted
    /// at its ends, and the others only move.
    pub fn follow(&mut self, change: &Change) {
        for (index, place) in self.list.iter_mut().enumerate() {
            let (start, end) = if index == self.at {
                (Side::Before, Side::After)
            } else if place.start == place.end {
                let side = if index < self.at { Side::Before } else { Side::After };
                (side, side)
            } else {
                (Side::After, Side::Before)
            };
            let start = change.map(place.start, start);
            *place = start..change.map(place.end, end).max(start);
        }
    }
}
