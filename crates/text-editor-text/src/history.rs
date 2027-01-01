use crate::{Change, Entry, Selection, Selections, Shared, Text};

/// The estimated size of an entry without its text, in bytes.
const ENTRY: usize = 40;

#[derive(Clone, Debug, Default)]
struct Step {
    parent: usize,
    children: Vec<usize>,
    next: usize,
    changes: Vec<(Change, Change)>,
    before: Selections,
    after: Selections,
    /// Whether no later change can join the step.
    is_sealed: bool,
    shared: Option<Shared>,
}

/// The undo tree. Its root is a step without changes, and only `forget_old` removes steps.
#[derive(Clone, Debug)]
pub struct History {
    steps: Vec<Step>,
    current: usize,
    open: bool,
    /// Whether the open step stays open for all later changes.
    is_held: bool,
    /// The step whose text was saved, or `None` if no step has the saved text.
    saved: Option<usize>,
    /// The entries since the last call of `take_entries`, or `None` if nothing records them.
    entries: Option<Vec<Entry>>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            steps: vec![Step::default()],
            current: 0,
            open: false,
            is_held: false,
            saved: Some(0),
            entries: None,
        }
    }
}

impl History {
    pub fn record(
        &mut self,
        change: Change,
        inverse: Change,
        before: Selections,
        after: Selections,
    ) {
        if let Some(entries) = &mut self.entries {
            let (before, change) = ((!self.open).then(|| before.clone()), change.clone());
            entries.push(Entry::Change { change, before, after: after.clone() });
        }
        if !self.open {
            let new = self.steps.len();
            let parent = &mut self.steps[self.current];
            parent.next = parent.children.len();
            parent.children.push(new);
            self.steps.push(Step { parent: self.current, before, ..Step::default() });
            self.current = new;
            self.open = true;
        }
        let step = &mut self.steps[self.current];
        step.changes.push((change, inverse));
        step.after = after;
    }

    pub const fn end_step(&mut self) {
        self.open &= self.is_held;
    }

    /// Keeps the step of the next change open, until a call with `false`.
    pub const fn hold_step(&mut self, is_held: bool) {
        if self.is_held != is_held {
            (self.open, self.is_held) = (false, is_held);
        }
    }

    /// Reopens a step for the next change, if it is the current step, is not sealed and does not
    /// have children.
    pub fn resume_step(&mut self, step: usize) {
        let is_sealed = step == 0 || self.steps[self.current].is_sealed;
        self.open = step == self.current && !is_sealed && self.branches() == 0;
    }

    /// Ends the current step for good and returns its number.
    pub fn seal_step(&mut self) -> usize {
        self.open = false;
        self.steps[self.current].is_sealed = true;
        self.current
    }

    pub fn set_saved(&mut self, step: Option<usize>) {
        self.saved = step;
        self.note(Entry::Saved { step });
    }

    pub const fn saved(&self) -> Option<usize> {
        self.saved
    }

    pub fn is_saved(&self) -> bool {
        self.saved == Some(self.current)
    }

    /// Returns the number of the current step. Undo returns to its parent.
    pub const fn step(&self) -> usize {
        self.current
    }

    /// Notes that a step is a part of a change of more than one document.
    pub fn share(&mut self, step: usize, shared: Shared) {
        // The root is only the first text, without a change.
        let is_valid = step != 0 && shared.own < shared.count;
        if let Some(own) = self.steps.get_mut(step).filter(|_| is_valid) {
            own.shared = Some(shared.clone());
            self.note(Entry::Shared { step, shared });
        }
    }

    /// Returns the change of more than one document that lies between the current step and `old`, if one of
    /// these steps comes directly after the other.
    pub fn shared_from(&self, old: usize) -> Option<&Shared> {
        let (before, after) = (old.min(self.current), old.max(self.current));
        let after = self.steps.get(after).filter(|step| step.parent == before)?;
        after.shared.as_ref()
    }

    /// Returns the steps before and after the part of a shared change in this document.
    pub fn steps_of(&self, change: u64) -> Option<([usize; 2], &Shared)> {
        self.steps.iter().enumerate().rev().find_map(|(number, step)| {
            let shared = step.shared.as_ref().filter(|shared| shared.change == change)?;
            Some(([step.parent, number], shared))
        })
    }

    /// Whether the step is the current one or an ancestor of it.
    pub fn has_step(&self, step: usize) -> bool {
        let mut at = self.current;
        // A parent always has a smaller number than its children.
        while at > step {
            at = self.steps[at].parent;
        }
        at == step
    }

    pub fn undo(&mut self) -> Option<(Vec<Change>, Selections)> {
        self.open = false;
        if self.current == 0 {
            return None;
        }
        let step = &self.steps[self.current];
        self.current = step.parent;
        let changes = step.changes.iter().rev().map(|(_, inverse)| inverse.clone()).collect();
        let before = step.before.clone();
        self.note(Entry::Go { step: self.current });
        Some((changes, before))
    }

    pub fn redo(&mut self, branch: Option<usize>) -> Option<(Vec<Change>, Selections)> {
        self.open = false;
        let step = &mut self.steps[self.current];
        let branch = branch.unwrap_or(step.next);
        let child = *step.children.get(branch)?;
        step.next = branch;
        self.current = child;
        let step = &self.steps[child];
        let changes = step.changes.iter().map(|(change, _)| change.clone()).collect();
        let after = step.after.clone();
        self.note(Entry::Go { step: child });
        Some((changes, after))
    }

    /// Returns the next step on the way to another one, or `None` if there is none.
    pub fn step_towards(&self, step: usize) -> Option<usize> {
        if step == self.current || step >= self.steps.len() {
            return None;
        }
        // A parent always has a smaller number than its children.
        let mut child = step;
        while self.steps[child].parent > self.current {
            child = self.steps[child].parent;
        }
        let is_below = child > self.current && self.steps[child].parent == self.current;
        Some(if is_below { child } else { self.steps[self.current].parent })
    }

    /// Moves to any step, with undo up to the last common step and redo from there.
    pub fn go(&mut self, step: usize) -> Option<(Vec<Change>, Selections)> {
        if step >= self.steps.len() {
            return None;
        }
        let (mut common, mut target) = (self.current, step);
        let mut down = Vec::new();
        // A parent always has a smaller number than its children.
        while common != target {
            if common > target {
                common = self.steps[common].parent;
            } else {
                down.push(target);
                target = self.steps[target].parent;
            }
        }
        let (mut changes, mut selections) = (Vec::new(), None);
        while self.current != common {
            let (undone, before) = self.undo()?;
            changes.extend(undone);
            selections = Some(before);
        }
        for child in down.into_iter().rev() {
            let children = &self.steps[self.current].children;
            let branch = children.iter().position(|other| *other == child);
            let (redone, after) = self.redo(branch)?;
            changes.extend(redone);
            selections = Some(after);
        }
        Some((changes, selections?))
    }

    fn note(&mut self, entry: Entry) {
        if let Some(entries) = &mut self.entries {
            entries.push(entry);
        }
    }

    /// Returns the entries since the last call, or `None` if nothing has recorded them.
    pub fn take_entries(&mut self) -> Option<Vec<Entry>> {
        self.entries.as_mut().map(std::mem::take)
    }

    /// Records all further entries.
    pub fn keep_entries(&mut self) {
        self.entries = Some(Vec::new());
    }

    /// Ends the record of the entries, so that a journal has to start again.
    pub fn stop_entries(&mut self) {
        self.entries = None;
    }

    /// Whether the tree has a step after its root.
    pub const fn has_steps(&self) -> bool {
        self.steps.len() > 1
    }

    /// Returns the text of the root and the entries that build the whole tree from it. `text` is the
    /// current one. In a branch without the current step, `redo` then takes the last child.
    pub fn whole(&self, text: &Text) -> (Text, Vec<Entry>) {
        let mut first = text.clone();
        let mut at = self.current;
        while at != 0 {
            let step = &self.steps[at];
            for (_, inverse) in step.changes.iter().rev() {
                let _ = inverse.apply(&mut first);
            }
            at = step.parent;
        }
        let mut entries = Vec::new();
        for (number, step) in self.steps.iter().enumerate().skip(1) {
            if step.parent != at {
                entries.push(Entry::Go { step: step.parent });
            }
            entries.extend(step.changes.iter().enumerate().map(|(index, (change, _))| {
                let before = (index == 0).then(|| step.before.clone());
                Entry::Change { change: change.clone(), before, after: step.after.clone() }
            }));
            let shared = step.shared.clone().map(|shared| Entry::Shared { step: number, shared });
            entries.extend(shared);
            at = number;
        }
        if at != self.current {
            entries.push(Entry::Go { step: self.current });
        }
        if self.saved != Some(0) {
            entries.push(Entry::Saved { step: self.saved });
        }
        (first, entries)
    }

    /// Adds a change from a journal. No later change can join its step.
    pub fn repeat(
        &mut self,
        change: Change,
        inverse: Change,
        before: Option<Selections>,
        after: Selections,
    ) {
        self.open = before.is_none() && self.current != 0;
        self.record(change, inverse, before.unwrap_or_default(), after);
        self.seal_step();
    }

    /// Removes the oldest steps until the entries of the others have at most `most` bytes. The new
    /// root is an ancestor of the current step, or the current step itself.
    pub fn forget_old(&mut self, most: usize) {
        let own = |(change, _): &(Change, Change)| {
            change.edits().iter().map(|edit| edit.text.len()).sum::<usize>() + ENTRY
        };
        // The size of all steps after each step.
        let mut sizes = vec![0; self.steps.len()];
        for (number, step) in self.steps.iter().enumerate().skip(1).rev() {
            sizes[step.parent] += sizes[number] + step.changes.iter().map(own).sum::<usize>();
        }
        let mut root = self.current;
        while root != 0 && sizes[self.steps[root].parent] <= most {
            root = self.steps[root].parent;
        }
        if root == 0 {
            return;
        }
        let mut numbers = vec![None; self.steps.len()];
        numbers[root] = Some(0);
        let mut kept = 1;
        for step in root + 1..self.steps.len() {
            if numbers[self.steps[step].parent].is_some() {
                numbers[step] = Some(kept);
                kept += 1;
            }
        }
        let old = std::mem::take(&mut self.steps);
        for (step, number) in old.into_iter().zip(&numbers) {
            let Some(number) = number else { continue };
            // All children of a kept step are kept.
            let children = step.children.iter().filter_map(|child| numbers[*child]).collect();
            self.steps.push(if *number == 0 {
                Step { children, next: step.next, is_sealed: true, ..Step::default() }
            } else {
                Step { parent: numbers[step.parent].unwrap_or_default(), children, ..step }
            });
        }
        self.current = numbers[self.current].unwrap_or_default();
        self.saved = self.saved.and_then(|step| numbers[step]);
        self.entries = None;
    }

    /// Moves all steps by the distance from `old` to `new`. All of their changes are after `old`.
    pub fn move_steps(
        &mut self,
        old: usize,
        new: usize,
        move_one: impl Fn(Selection) -> Selection,
    ) {
        for step in &mut self.steps {
            for (change, inverse) in &mut step.changes {
                change.shift(old, new);
                inverse.shift(old, new);
            }
            step.before = step.before.map(&move_one);
            step.after = step.after.map(&move_one);
        }
    }

    pub fn branches(&self) -> usize {
        self.steps[self.current].children.len()
    }
}
