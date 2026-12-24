use crate::{Change, Selections};

#[derive(Clone, Debug, Default)]
struct Step {
    parent: usize,
    children: Vec<usize>,
    next: usize,
    changes: Vec<(Change, Change)>,
    before: Selections,
    after: Selections,
}

/// A tree of steps. The root holds no change, and nothing ever leaves the tree.
#[derive(Clone, Debug)]
pub struct History {
    steps: Vec<Step>,
    current: usize,
    open: bool,
}

impl Default for History {
    fn default() -> Self {
        Self { steps: vec![Step::default()], current: 0, open: false }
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
        self.open = false;
    }

    /// Lets the next change join a step if nothing came after it.
    pub fn resume_step(&mut self, step: usize) {
        self.open = step != 0 && step == self.current && self.branches() == 0;
    }

    /// The number of the last step. Undo goes back to the one before.
    pub const fn step(&self) -> usize {
        self.current
    }

    /// Whether the text holds the changes of a step.
    pub fn has_step(&self, step: usize) -> bool {
        let mut at = self.current;
        // The steps before a step have smaller numbers.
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

    pub fn branches(&self) -> usize {
        self.steps[self.current].children.len()
    }
}
