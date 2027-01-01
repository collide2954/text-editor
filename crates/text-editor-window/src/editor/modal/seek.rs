//! A search as the target of a movement or of an operator.

use std::ops::Range;

use text_editor_plugin::keys::{Goal, Step, Target};
use text_editor_text::{Query, has_spaces, is_in_word, word_at};

use crate::editor::search::{LastSearch, NO_SEARCH, next_match};
use crate::editor::{Editor, Effect};

/// A step that goes to a match, and waits for the input of the search.
#[derive(Clone, Debug)]
pub struct Searching {
    step: Step,
    count: Option<usize>,
    register: Option<char>,
    pub rest: Vec<Step>,
}

/// The matches of a search, with the start of the word if that was the input.
pub struct Found {
    matches: Vec<Range<usize>>,
    pub is_forward: bool,
    word: Option<usize>,
}

impl Found {
    /// Returns the start of the match for a cursor, and whether it is behind the end of the text or
    /// before its start.
    pub fn next(&self, head: usize, count: usize) -> Option<(usize, bool)> {
        let is_forward = self.is_forward;
        let head = self.word.unwrap_or(head);
        let first = next_match(&self.matches, head + usize::from(is_forward), is_forward)?;
        let (all, more) = (self.matches.len(), (count - 1) % self.matches.len());
        let place = if is_forward { first + more } else { first + all - more } % all;
        let start = self.matches[place].start;
        let is_around = if is_forward { start <= head } else { start >= head };
        Some((start, is_around || count > all))
    }
}

impl Editor {
    /// Asks for the text that a step goes to. Returns whether the step waits for it.
    pub(super) fn wait_for_search(&mut self, step: &Step) -> bool {
        let goal = Goal::Match { is_opposite: false };
        let (is_forward, step) = match step {
            Step::Go(Goal::Search { is_forward }) => (*is_forward, Step::Go(goal)),
            Step::Operate(operator, Some(Target::Go(Goal::Search { is_forward })), mode) => {
                (*is_forward, Step::Operate(*operator, Some(Target::Go(goal)), *mode))
            }
            _ => return false,
        };
        if self.prompt.is_some() {
            return false;
        }
        let head = self.heads().last().copied().unwrap_or(0);
        self.ask_for_search(is_forward);
        let Some((search, _)) = self.search() else { return false };
        search.start_at(head);
        let (count, register) = (self.modes.count, self.modes.register);
        self.modes.searching = Some(Searching { step, count, register, rest: Vec::new() });
        true
    }

    /// Ends the search, and runs the step that waits for it.
    pub(in crate::editor) fn finish_search(&mut self) -> Vec<Effect> {
        let Some(Searching { step, count, register, rest }) = self.modes.searching.take() else {
            self.end_search();
            return Vec::new();
        };
        self.cancel_search();
        (self.modes.count, self.modes.register) = (count, register);
        self.modes.has_failed = false;
        self.hold_step();
        let effects = self.run_step(&step, &[]);
        self.run_later(effects, &rest)
    }

    /// Ends the search for the key of another command. An operator does not run then.
    pub(in crate::editor) fn leave_search(&mut self) -> Vec<Effect> {
        let waiting = self.modes.searching.as_ref().map(|searching| &searching.step);
        if matches!(waiting, Some(Step::Operate(..))) {
            self.cancel_search();
            return Vec::new();
        }
        self.finish_search()
    }

    /// Drops the step that waits for a search.
    pub(in crate::editor) fn end_searching(&mut self) {
        if self.modes.searching.take().is_some() {
            self.end_command();
        }
    }

    /// Returns the matches of the last search, or of a search for the word at the cursor.
    pub(super) fn found(&mut self, goal: Goal) -> Option<Found> {
        if self.prompt.is_some() {
            return None;
        }
        let mut word = None;
        if let Goal::WordMatch { is_forward } = goal {
            let head = self.heads().last().copied()?;
            let (range, own, edges) = self.with_document(|document| {
                let text = document.text();
                let range = word_at(text, head)?;
                let own = text.slice(range.clone());
                // For a regular expression, a word continues in another script.
                let has_ends = own.chars().all(has_spaces);
                let beside = [
                    range.start.saturating_sub(1)..range.start,
                    range.end..text.len().min(range.end + 1),
                ];
                let edges = beside.map(|beside| {
                    let is_end = has_ends && !text.slice(beside).contains(is_in_word);
                    if is_end { r"\b" } else { "" }
                });
                Some((range, own, edges))
            })?;
            let [start, end] = edges;
            let input = format!("(?-i){start}{}{end}", Query::escape(&own));
            self.last_search = Some(LastSearch { input, is_regex: true, is_forward });
            word = Some(range.start);
        }
        let Some(LastSearch { input, is_regex, is_forward }) = self.last_search.clone() else {
            self.message = NO_SEARCH.into();
            return None;
        };
        let is_opposite = matches!(goal, Goal::Match { is_opposite: true });
        let matches = Query::new(&input, is_regex).map(|query| self.matches(&query));
        match matches {
            Ok(matches) if !matches.is_empty() => {
                return Some(Found { matches, is_forward: is_forward != is_opposite, word });
            }
            Ok(_) => self.message = format!("No match for {input}"),
            Err(problem) => self.message = problem,
        }
        None
    }

    pub(super) fn tell_way(&mut self, is_forward: bool) {
        let end = if is_forward { "start" } else { "end" };
        self.message = format!("The search continued at the {end}");
    }
}
