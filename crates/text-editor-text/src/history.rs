use crate::{Change, Selection, Selections};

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
}

/// The undo tree. Its root is a step without changes, and no step is ever removed.
#[derive(Clone, Debug)]
pub struct History {
    steps: Vec<Step>,
    current: usize,
    open: bool,
    /// Whether the open step stays open for all later changes.
    is_held: bool,
    /// The step whose text was saved, or `None` if no step has the saved text.
    saved: Option<usize>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            steps: vec![Step::default()],
            current: 0,
            open: false,
            is_held: false,
            saved: Some(0),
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

    pub const fn set_saved(&mut self, step: Option<usize>) {
        self.saved = step;
    }

    pub fn is_saved(&self) -> bool {
        self.saved == Some(self.current)
    }

    /// Returns the number of the current step. Undo returns to its parent.
    pub const fn step(&self) -> usize {
        self.current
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
        Some((changes, step.before.clone()))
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
        Some((changes, step.after.clone()))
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
