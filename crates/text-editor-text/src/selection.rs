use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::{Change, Side};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub const fn cursor(position: usize) -> Self {
        Self { anchor: position, head: position }
    }

    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub const fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    /// Returns the selection of the same text after a change, without text that is inserted at its
    /// start or end.
    pub(crate) fn after(self, change: &Change) -> Self {
        let Range { start, end } = self.range();
        let end_after = change.map(end, Side::Before);
        let start_after =
            if start == end { end_after } else { change.map(start, Side::After).min(end_after) };
        if self.head < self.anchor {
            Self { anchor: end_after, head: start_after }
        } else {
            Self { anchor: start_after, head: end_after }
        }
    }

    /// Returns the selection of the same text after `change` has moved the position `old` to `new`.
    /// All edits of the change are before `old`.
    pub(crate) fn after_start(self, old: usize, new: usize, change: &Change) -> Self {
        if self.range().end < old {
            let Self { anchor, head } = self.after(change);
            return Self { anchor: anchor.min(new), head: head.min(new) };
        }
        let moved = |position: usize| {
            if position < old {
                change.map(position, Side::After).min(new)
            } else {
                position - old + new
            }
        };
        Self { anchor: moved(self.anchor), head: moved(self.head) }
    }

    /// Returns the selection of the same lines after a change, with the text that is inserted at its
    /// start or end. A cursor moves behind inserted text.
    pub(crate) fn around(self, change: &Change) -> Self {
        let Range { start, end } = self.range();
        let end_after = change.map(end, Side::After);
        let start = if start == end { end_after } else { change.map(start, Side::Before) };
        if self.head < self.anchor {
            Self { anchor: end_after, head: start }
        } else {
            Self { anchor: start, head: end_after }
        }
    }
}

/// One or more selections in document order, without overlaps. The primary selection is the last
/// one that was added.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "(Vec<Selection>, usize)", into = "(Vec<Selection>, usize)")]
pub struct Selections {
    list: Vec<Selection>,
    primary: usize,
    /// The positions of the visible cursors, if they are not at the heads. A cursor on the last
    /// character of a selection is before its head.
    cursors: Option<Vec<usize>>,
}

impl From<(Vec<Selection>, usize)> for Selections {
    fn from((list, primary): (Vec<Selection>, usize)) -> Self {
        Self::with_primary(list, primary)
    }
}

/// The positions of the visible cursors are not part of it.
impl From<Selections> for (Vec<Selection>, usize) {
    fn from(selections: Selections) -> Self {
        (selections.list, selections.primary)
    }
}

impl Default for Selections {
    fn default() -> Self {
        Self::from_list(vec![Selection::default()], 0)
    }
}

impl Selections {
    pub fn new(list: Vec<Selection>) -> Self {
        let primary = list.len().saturating_sub(1);
        Self::with_primary(list, primary)
    }

    const fn from_list(list: Vec<Selection>, primary: usize) -> Self {
        Self { list, primary, cursors: None }
    }

    /// Sets the positions of the visible cursors, with that of the primary selection at the end. A
    /// movement or a change moves them back to the heads.
    #[must_use]
    pub fn with_cursors(self, cursors: Vec<usize>) -> Self {
        Self { cursors: Some(cursors).filter(|cursors| !cursors.is_empty()), ..self }
    }

    /// Returns the positions of the visible cursors.
    pub fn cursors(&self) -> impl Iterator<Item = usize> + '_ {
        let heads = self.list.iter().filter(|_| self.cursors.is_none());
        let own = self.cursors.as_deref().unwrap_or_default().iter().copied();
        own.chain(heads.map(|selection| selection.head))
    }

    /// Returns the position of the visible cursor of the primary selection.
    pub fn cursor(&self) -> usize {
        let last = self.cursors.as_ref().and_then(|cursors| cursors.last());
        last.copied().unwrap_or(self.primary().head)
    }

    fn with_primary(list: Vec<Selection>, primary: usize) -> Self {
        let mut marked: Vec<_> = list
            .into_iter()
            .enumerate()
            .map(|(at, selection)| (selection, at == primary))
            .collect();
        marked.sort_by_key(|(selection, _)| (selection.range().start, selection.range().end));
        let mut merged: Vec<(Selection, bool)> = Vec::with_capacity(marked.len());
        for (selection, is_primary) in marked {
            match merged.last_mut() {
                Some((previous, was_primary)) if meet(*previous, selection) => {
                    *previous = join(*previous, selection);
                    *was_primary |= is_primary;
                }
                _ => merged.push((selection, is_primary)),
            }
        }
        if merged.is_empty() {
            return Self::default();
        }
        let primary = merged.iter().position(|(_, is_primary)| *is_primary).unwrap_or(0);
        Self::from_list(merged.into_iter().map(|(selection, _)| selection).collect(), primary)
    }

    pub fn iter(&self) -> impl Iterator<Item = Selection> + '_ {
        self.list.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn primary(&self) -> Selection {
        self.list[self.primary]
    }

    #[must_use]
    pub fn only_primary(&self) -> Self {
        Self::from_list(vec![self.primary()], 0)
    }

    /// Returns the selections after `move_one` has moved each of them. Those that then overlap are
    /// merged.
    #[must_use]
    pub fn map(&self, move_one: impl FnMut(Selection) -> Selection) -> Self {
        Self::with_primary(self.iter().map(move_one).collect(), self.primary)
    }

    /// Returns the selections of the same text after a change that the user did not type.
    #[must_use]
    pub fn moved(&self, change: &Change) -> Self {
        self.map(|selection| selection.after(change))
    }

    pub(crate) fn after(&self, change: &Change) -> Self {
        self.map(|selection| Selection::cursor(change.map(selection.range().end, Side::After)))
    }

    pub(crate) fn within(&self, length: usize) -> Self {
        self.convert(|position| position.min(length))
    }

    /// Returns the selections with all positions converted, also those of the visible cursors.
    #[must_use]
    pub fn convert(&self, convert: impl Fn(usize) -> usize) -> Self {
        let converted = self.map(|Selection { anchor, head }| Selection {
            anchor: convert(anchor),
            head: convert(head),
        });
        let cursors = self.cursors.as_ref();
        let cursors = cursors.map(|cursors| cursors.iter().map(|own| convert(*own)).collect());
        Self { cursors, ..converted }
    }
}

fn meet(first: Selection, second: Selection) -> bool {
    let (first, second) = (first.range(), second.range());
    second.start < first.end || second.start == first.end && (first.is_empty() || second.is_empty())
}

fn join(first: Selection, second: Selection) -> Selection {
    let start = first.range().start;
    let end = first.range().end.max(second.range().end);
    let backward = first.head < first.anchor || second.head < second.anchor;
    if backward {
        Selection { anchor: end, head: start }
    } else {
        Selection { anchor: start, head: end }
    }
}
