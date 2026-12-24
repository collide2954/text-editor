use std::ops::Range;

use text_editor_protocol::Entry;
use text_editor_text::{Change, Side, Text};

use crate::screen::{cut, length};

/// The most rows that the list takes on the screen.
const ROWS: usize = 10;
/// The most cells of a label, and of the detail beside it.
const PART: usize = 40;
/// How many entries give the list its width, so that it stays the same while the user moves in it.
const MEASURED: usize = 100;

/// The names that can go on at the cursor.
#[derive(Clone, Debug)]
pub struct List {
    /// The number of the list on the host.
    pub id: u64,
    /// Where the letters begin that the user typed.
    pub start: usize,
    entries: Vec<Entry>,
    /// What the letters are compared with, in small letters. They are made once, not for each key.
    small: Vec<String>,
    /// The entries that match, with the best one first.
    matching: Vec<usize>,
    chosen: usize,
    top: usize,
}

/// The list as the window draws it, in rows and cells of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListPane {
    pub row: usize,
    pub cell: usize,
    pub width: usize,
    /// The label and the detail of each entry.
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

    /// Keeps the entries that match the letters before the cursor, and says whether there are any.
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

    /// Goes to the next entry or to the one before, and around at the ends.
    pub fn choose(&mut self, forward: bool) {
        let count = self.matching.len().max(1);
        self.chosen = (self.chosen + if forward { 1 } else { count - 1 }) % count;
    }

    /// Stays at the entry that the user went to in an older list.
    pub fn keep_choice(&mut self, old: &Self) {
        let Some((_, wanted)) = old.chosen().filter(|_| old.chosen > 0) else { return };
        let same = |entry: &Entry| (&entry.label, &entry.detail) == (&wanted.label, &wanted.detail);
        let place = self.matching.iter().position(|&index| same(&self.entries[index]));
        self.chosen = place.unwrap_or_default();
    }

    /// The chosen entry with its number on the host.
    pub fn chosen(&self) -> Option<(usize, &Entry)> {
        let index = *self.matching.get(self.chosen)?;
        Some((index, self.entries.get(index)?))
    }

    /// Places the list under the row of the cursor, or above it when there is more room.
    pub fn pane(&mut self, cursor: (usize, usize), rows: usize, cells: usize) -> Option<ListPane> {
        let (above, cell) = cursor;
        let below = rows.saturating_sub(above + 1);
        let wanted = self.matching.len().min(ROWS);
        let (row, count) = if below >= wanted || below >= above {
            (above + 1, wanted.min(below))
        } else {
            (above - wanted.min(above), wanted.min(above))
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
            cell: cell.min(cells - width),
            width,
            entries: entries.collect(),
            chosen: self.chosen - self.top,
        })
    }
}

/// The letters that the user typed, ready for the comparison with many names.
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

    /// How well a name matches: it starts with the letters, it does without their case, or it has
    /// them in their order.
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

/// The places in an accepted entry that the user fills in.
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

    /// Goes to the next place or to the one before, and says whether there was one.
    pub const fn step(&mut self, forward: bool) -> bool {
        let is_there = if forward { self.at + 1 < self.list.len() } else { self.at > 0 };
        if is_there {
            self.at = if forward { self.at + 1 } else { self.at - 1 };
        }
        is_there
    }

    /// The current place grows with what is typed into it. The others only move.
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
