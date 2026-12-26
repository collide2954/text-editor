//! `go-to-letters`, which labels every place on the screen with two letters, and jumps to one.

use std::ops::Range;

use text_editor_text::{Query, Selection};

use super::prompts::{Prompt, Purpose};
use super::reading::Focused;
use super::search::SWITCH;
use super::{CANCEL, Editor, Effect};
use crate::key::{Key, Name};
use crate::screen::{Label, Row};

/// The letters of the labels. The ones under the fingers are first.
const LETTERS: &[u8; 26] = b"asdfghjklqwertyuiopzxcvbnm";

/// The number of typed letters before the labels show.
const TYPED: usize = 2;

/// A place on the screen with a label.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    range: Range<usize>,
    label: String,
}

/// The places with the typed letters, which are empty before the second letter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Targets {
    all: Vec<Target>,
    /// The typed part of a label.
    typed: String,
}

/// Returns labels for this many places, the shortest ones first. Two letters are enough for 676
/// places, and the labels end there.
fn labels(count: usize) -> impl Iterator<Item = String> {
    let letters = || LETTERS.iter().copied().map(char::from);
    // Each letter at the start of longer labels adds 26 labels and removes a short one.
    let long = count.saturating_sub(LETTERS.len()).div_ceil(LETTERS.len() - 1).min(LETTERS.len());
    let short = LETTERS.len() - long;
    let pairs = letters().skip(short).flat_map(move |first| {
        letters().map(move |second| [first, second].into_iter().collect::<String>())
    });
    letters().take(short).map(String::from).chain(pairs).take(count)
}

impl Editor {
    /// Returns the targets of the open prompt and its input.
    const fn targets(&mut self) -> Option<(&mut Targets, &mut String)> {
        match &mut self.prompt {
            Some(Prompt { purpose: Purpose::Letters(targets), input, .. }) => {
                Some((targets, input))
            }
            _ => None,
        }
    }

    pub(super) const fn asks_for_letters(&self) -> bool {
        matches!(self.prompt, Some(Prompt { purpose: Purpose::Letters(_), .. }))
    }

    /// Whether the next key is a letter of a label.
    pub(super) fn has_labels(&self) -> bool {
        let purpose = self.prompt.as_ref().map(|prompt| &prompt.purpose);
        matches!(purpose, Some(Purpose::Letters(targets)) if !targets.all.is_empty())
    }

    pub(super) fn ask_for_letters(&mut self) {
        if self.searched().is_some() {
            self.ask("Go to letters: ".into(), Purpose::Letters(Targets::default()));
        } else {
            self.message = SWITCH.into();
        }
    }

    pub(super) fn close_letters(&mut self) {
        self.prompt.take_if(|prompt| matches!(prompt.purpose, Purpose::Letters(_)));
    }

    /// Passes a key to the prompt. The key of another command closes the prompt and then runs its
    /// command.
    pub(super) fn press_in_letters(&mut self, key: Key) -> Vec<Effect> {
        match (key.name, key.typed()) {
            _ if key == CANCEL || key.name == Name::Escape => self.close_letters(),
            (Name::Backspace, _) => self.remove_letter(),
            (_, Some(character)) => self.type_letter(character),
            _ => {
                self.close_letters();
                return self.press_one(key);
            }
        }
        Vec::new()
    }

    fn remove_letter(&mut self) {
        let Some((targets, input)) = self.targets() else { return };
        if targets.typed.pop().is_none() {
            input.pop();
            targets.all.clear();
        }
    }

    /// Types the first letters of a pasted string or of an input method. It never types a label.
    pub(super) fn paste_letters(&mut self, text: &str) {
        for character in text.lines().next().unwrap_or_default().chars() {
            if !self.asks_for_letters() || self.has_labels() {
                return;
            }
            self.type_letter(character);
        }
    }

    fn type_letter(&mut self, character: char) {
        if self.has_labels() {
            self.type_label(character.to_ascii_lowercase());
            return;
        }
        let Some((_, input)) = self.targets() else { return };
        input.push(character);
        if input.chars().count() < TYPED {
            return;
        }
        let input = input.clone();
        let found = self.find_targets(&input);
        match found.as_slice() {
            [] => {
                self.close_letters();
                self.message = format!("Not on the screen: {input}");
            }
            [Target { range, .. }] => self.jump_to(range.start),
            _ => {
                if let Some((targets, _)) = self.targets() {
                    targets.all = found;
                }
            }
        }
    }

    /// Types a letter of a label. A letter that no label has is ignored. After a change of the text,
    /// the user has not yet seen the present labels, so the letter is ignored too.
    fn type_label(&mut self, letter: char) {
        if self.renew_labels() {
            return;
        }
        let Some((targets, _)) = self.targets() else { return };
        targets.typed.push(letter);
        let typed = &targets.typed;
        if let Some(target) = targets.all.iter().find(|target| target.label == *typed) {
            let position = target.range.start;
            self.jump_to(position);
        } else if !targets.all.iter().any(|target| target.label.starts_with(typed)) {
            targets.typed.pop();
        }
    }

    /// Finds the labeled places in the pane or in the file again, if it has the keyboard focus.
    pub(super) fn renew_labels_in(&mut self, pane: bool) {
        if self.in_pane == pane {
            self.renew_labels();
        }
    }

    /// Finds the labeled places again, because the text can change or scroll while the prompt is
    /// open. Returns whether they have changed.
    fn renew_labels(&mut self) -> bool {
        if !self.has_labels() {
            return false;
        }
        let Some((_, input)) = self.targets() else { return false };
        let input = input.clone();
        let found = self.find_targets(&input);
        if found.is_empty() {
            self.close_letters();
            return true;
        }
        let Some((targets, _)) = self.targets() else { return false };
        let has_changed = targets.all != found;
        if has_changed {
            *targets = Targets { all: found, typed: String::new() };
        }
        has_changed
    }

    /// Returns the visible places with these letters, except the one at the cursor. The nearest ones
    /// come first and have the shortest labels.
    fn find_targets(&mut self, input: &str) -> Vec<Target> {
        let Ok(query) = Query::new(input, false) else { return Vec::new() };
        let Some(Focused { document, .. }) = self.searched() else { return Vec::new() };
        let head = document.selections().primary().head;
        let mut found = match self.covering().filter(|_| self.in_documentation()) {
            Some(covering) => covering.find_shown(&query),
            None => self.file().find_shown(&query),
        };
        found.retain(|range| range.start != head);
        found.sort_by_key(|range| range.start.abs_diff(head));
        let labels = labels(found.len());
        found.into_iter().zip(labels).map(|(range, label)| Target { range, label }).collect()
    }

    /// Closes the prompt and moves the cursor. The position before it is saved for `go-back`.
    fn jump_to(&mut self, position: usize) {
        self.close_letters();
        let Some(Focused { document, .. }) = self.searched() else { return };
        let old = document.selections().primary().head;
        self.reach(None, Some(Selection::cursor(position)));
        if !self.in_pane {
            self.tracker.pulse();
        }
        self.save_jump(old);
    }

    /// Adds the labels to the rows of the file.
    pub(super) fn label_rows(&self, rows: &mut [Row]) {
        if !self.in_pane {
            self.add_labels(rows, |rows, matches| self.file().mark_found(rows, matches, None));
        }
    }

    /// Adds the labels to the rows of the read-only document.
    pub(super) fn label_rows_in_pane(&self, rows: &mut [Row]) {
        if let Some(covering) = self.covering().filter(|_| self.in_documentation()) {
            self.add_labels(rows, |rows, matches| covering.mark_found(rows, matches, None));
        }
    }

    /// Adds the labels to rows, with a function that finds the cells of ranges. A label has the
    /// place of the characters below it.
    fn add_labels(&self, rows: &mut [Row], mark: impl FnOnce(&mut [Row], &[Range<usize>])) {
        let Some(Prompt { purpose: Purpose::Letters(targets), .. }) = &self.prompt else { return };
        if targets.all.is_empty() {
            return;
        }
        let mut left: Vec<(Range<usize>, &str)> =
            targets.all.iter().filter_map(remaining(targets)).collect();
        left.sort_by_key(|(range, _)| range.start);
        let (ranges, labels): (Vec<_>, Vec<_>) = left.into_iter().unzip();
        mark(rows, &ranges);
        let mut last = None;
        for row in rows {
            row.is_dimmed = true;
            for found in std::mem::take(&mut row.found) {
                // The second row of a wrapped match does not repeat its label.
                if last.replace(found.index) != Some(found.index)
                    && let Some(text) = labels.get(found.index)
                {
                    let cells = found.cells.start..found.cells.start + text.len();
                    row.clear(&cells);
                    row.labels.push(Label { cell: cells.start, text: (*text).to_owned() });
                }
            }
        }
    }
}

/// Returns the range of a target and the part of its label that is still to type, unless another
/// label was started.
fn remaining(targets: &Targets) -> impl Fn(&Target) -> Option<(Range<usize>, &str)> {
    |target| {
        let rest = target.label.strip_prefix(targets.typed.as_str())?;
        Some((target.range.clone(), rest))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::labels;

    #[test]
    fn no_label_is_the_start_of_another_one() {
        for count in [0, 1, 26, 27, 51, 52, 300, 676, 700] {
            let all: Vec<String> = labels(count).collect();
            assert_eq!(all.len(), count.min(676));
            assert!(all.is_sorted_by_key(String::len));
            let distinct: BTreeSet<&String> = all.iter().collect();
            assert_eq!(distinct.len(), all.len());
            let is_start = |label: &&String| {
                all.iter().any(|other| other != *label && other.starts_with(label.as_str()))
            };
            assert_eq!(all.iter().find(is_start), None);
        }
    }

    #[test]
    fn a_few_places_more_make_only_a_few_labels_long() {
        let long = |count| labels(count).filter(|label| label.len() == 2).count();
        assert_eq!([26, 27, 51, 52].map(long), [0, 2, 26, 28]);
    }
}
