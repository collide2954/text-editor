use std::ops::Range;

use text_editor_protocol::{Answer, Call, FileId, Problem};
use text_editor_text::{Selection, Selections};

use super::{Editor, Effect, Here, Lookup, Waiting, explain};

/// The selections since the first `grow-selection`. They are valid until the file or its selections
/// change in another way.
#[derive(Debug)]
pub struct Growth {
    file: FileId,
    revision: u64,
    /// The syntax nodes around each of the first selections, from the innermost to the outermost.
    nodes: Vec<Vec<Range<usize>>>,
    /// The first selections and each larger step. The last one is current.
    steps: Vec<Selections>,
}

impl Growth {
    /// Returns the selections of the next step, in which each selection has grown by one node.
    fn next(&self) -> Option<Selections> {
        let first = self.steps.first()?;
        let mut nodes = self.nodes.iter();
        let next = first.map(|selection| {
            let own = selection.range();
            let is_larger = |node: &&Range<usize>| {
                node.start <= own.start && own.end <= node.end && node.len() > own.len()
            };
            let mut larger = nodes.next().into_iter().flatten().filter(is_larger);
            let node = larger.clone().nth(self.steps.len() - 1).or_else(|| larger.next_back());
            // As in Emacs, the cursor is at the start.
            node.map_or(selection, |node| Selection { anchor: node.end, head: node.start })
        });
        (self.steps.last() != Some(&next)).then_some(next)
    }
}

/// A pending request for syntax nodes, with the number of steps to take after the response.
#[derive(Clone, Copy, Debug)]
pub struct Growing {
    here: Here,
    steps: usize,
}

impl Editor {
    /// Selects the next larger syntax node around each selection.
    pub(super) fn grow_selection(&mut self) -> Vec<Effect> {
        let Some(here) = self.here() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        if self.has_growth() {
            self.grow(1);
            return Vec::new();
        }
        if let Some(growing) = self.growing.as_mut().filter(|growing| growing.here == here) {
            growing.steps += 1;
            return Vec::new();
        }
        self.growing = Some(Growing { here, steps: 1 });
        let selections = self.document().selections();
        let positions = selections.iter().map(|selection| selection.range().start).collect();
        let call = Call::SyntaxNodes { file: here.file, positions };
        vec![self.send(call, Waiting::Lookup(Lookup::SyntaxNodes(here)))]
    }

    pub(super) fn receive_syntax_nodes(&mut self, here: Here, result: Result<Answer, Problem>) {
        let growing = self.growing.take_if(|growing| growing.here == here);
        let Some(Growing { steps, .. }) = growing else { return };
        if self.here() != Some(here) || self.prompt.is_some() {
            return;
        }
        match result {
            Ok(Answer::SyntaxNodes(nodes)) => {
                let first = self.document().selections().clone();
                let (file, revision) = (here.file, here.revision);
                self.growth = Some(Growth { file, revision, nodes, steps: vec![first] });
                self.grow(steps);
            }
            Ok(_) => {}
            Err(problem) => self.message = explain(&problem),
        }
    }

    /// Returns to the selections before the last `grow-selection`.
    pub(super) fn shrink_selection(&mut self) {
        let has_growth = self.has_growth();
        let steps = self.growth.as_mut().map(|growth| &mut growth.steps);
        let steps = steps.filter(|steps| has_growth && steps.len() > 1);
        let Some(steps) = steps else {
            self.message = "The selection has not grown".into();
            return;
        };
        steps.pop();
        let last = steps.last().cloned().unwrap_or_default();
        self.select_node(&last);
    }

    /// Whether the last command that changed the selections was to grow or to shrink them.
    fn has_growth(&self) -> bool {
        let file = self.file();
        self.growth.as_ref().is_some_and(|growth| {
            (Some(growth.file), growth.revision) == (file.id(), file.revision)
                && growth.steps.last() == Some(file.document.selections())
        })
    }

    fn grow(&mut self, steps: usize) {
        for _ in 0..steps {
            let Some(growth) = &mut self.growth else { return };
            let Some(next) = growth.next() else {
                self.message = "Nothing larger to select".into();
                return;
            };
            growth.steps.push(next.clone());
            self.select_node(&next);
        }
    }

    /// Selects without a scroll, because the start of a long function can be out of view.
    fn select_node(&mut self, selections: &Selections) {
        self.marking = false;
        let file = self.file_mut();
        file.document.select(selections);
        file.follows = false;
    }
}
