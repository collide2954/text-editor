use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::cells::{Cell, Format, cells};
use crate::names::{Effect, Names, names};

/// How many deleted cells the book remembers, for one that comes back.
const GONE: usize = 100;

/// A cell, which stays the same one while its code and its place change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CellId(pub u32);

/// How the result of a cell compares with the one of a new Python that runs all cells in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The cell never ran.
    New,
    Fresh,
    /// The cell failed, and would fail again.
    Failed,
    Old,
}

/// For each name that a cell used, the number of the run that gave the value.
type Inputs = BTreeMap<String, u64>;

#[derive(Clone, Debug)]
struct Run {
    number: u64,
    /// The first of the runs with this code, when no other code of the cell ran in between.
    since: u64,
    code: String,
    inputs: Inputs,
    /// The Python of this run has ended.
    is_over: bool,
    has_failed: bool,
}

#[derive(Clone, Debug)]
struct Known {
    id: CellId,
    cell: Cell,
    names: Names,
    run: Option<Run>,
}

impl Known {
    fn number(&self) -> u64 {
        self.run.as_ref().map_or(NEVER, |run| run.number)
    }

    /// The first of the runs that a new one with this number repeats.
    fn since(&self, number: u64) -> u64 {
        let same = self.run.as_ref().filter(|run| !run.is_over && run.code == self.cell.code);
        same.map_or(number, |run| run.since)
    }
}

/// The number of a run that did not happen.
const NEVER: u64 = 0;

/// No run is as late as this one. In a render, no cell repeats itself.
const ONCE: u64 = u64::MAX;

/// The cells of one file with what ran so far.
///
/// The book keeps no results. It says which of them a render would give again.
#[derive(Clone, Debug)]
pub struct Book {
    format: Format,
    cells: Vec<Known>,
    /// Cells that ran and are not in the text now, with the last one at the end.
    gone: VecDeque<Known>,
    python: Values,
    next: u32,
    runs: u64,
}

impl Book {
    pub fn new(format: Format, text: &str) -> Self {
        let mut book = Self {
            format,
            cells: Vec::new(),
            gone: VecDeque::new(),
            python: Values::default(),
            next: 0,
            runs: NEVER,
        };
        book.update(text);
        book
    }

    pub fn cells(&self) -> impl Iterator<Item = (CellId, &Cell)> {
        self.cells.iter().map(|known| (known.id, &known.cell))
    }

    /// The cell with a line of the text.
    pub fn at(&self, line: usize) -> Option<CellId> {
        self.cells.iter().find(|known| known.cell.lines.contains(&line)).map(|known| known.id)
    }

    /// Reads the text again after a change. Each cell keeps its number as long as it can be found.
    pub fn update(&mut self, text: &str) {
        let mut new = cells(self.format, text);
        let mut old = std::mem::take(&mut self.cells);
        let is_same = |(old, new): &(&Known, &Cell)| old.cell.code == new.code;
        let before = old.iter().zip(&new).take_while(is_same).count();
        let after = old[before..].iter().rev().zip(new[before..].iter().rev());
        let after = after.take_while(is_same).count();
        let new_end = new.split_off(new.len() - after);
        let old_end = old.split_off(old.len() - after);
        let new_middle = new.split_off(before);
        let mut old_middle: VecDeque<_> = old.split_off(before).into();
        let place = |(known, cell): (Known, Cell)| Known { cell, ..known };

        // Cells with the same code go first, and then the others in their order.
        let same: Vec<_> = new_middle
            .iter()
            .map(|cell| take(&mut old_middle, cell).or_else(|| take(&mut self.gone, cell)))
            .collect();
        let middle = new_middle.into_iter().zip(same).map(|(cell, same)| {
            if let Some(known) = same {
                return Known { cell, ..known };
            }
            let names = names(&cell.code);
            if let Some(known) = old_middle.pop_front() {
                return Known { cell, names, ..known };
            }
            self.next += 1;
            Known { id: CellId(self.next), cell, names, run: None }
        });
        let middle: Vec<_> = middle.collect();
        self.cells.extend(old.into_iter().zip(new).map(place));
        self.cells.extend(middle);
        self.cells.extend(old_end.into_iter().zip(new_end).map(place));
        self.gone.extend(old_middle.into_iter().filter(|known| known.run.is_some()));
        self.gone.drain(..self.gone.len().saturating_sub(GONE));
    }

    /// Notes that Python runs a cell now, with its present code.
    pub fn run(&mut self, id: CellId) {
        let Some(known) = self.cells.iter_mut().find(|known| known.id == id) else { return };
        self.runs += 1;
        let (number, since) = (self.runs, known.since(self.runs));
        let inputs = self.python.run(id, number, since, &known.names);
        let code = known.cell.code.clone();
        known.run = Some(Run { number, since, code, inputs, is_over: false, has_failed: false });
    }

    /// Notes that the last run of a cell did not reach the end of its code.
    pub fn fail(&mut self, id: CellId) {
        let mut known = self.cells.iter_mut().chain(&mut self.gone);
        if let Some(run) = known.find(|known| known.id == id).and_then(|known| known.run.as_mut()) {
            run.has_failed = true;
        }
    }

    /// Notes that a new Python starts, which knows no names.
    pub fn restart(&mut self) {
        self.python = Values::default();
        let known = self.cells.iter_mut().chain(&mut self.gone);
        known.filter_map(|known| known.run.as_mut()).for_each(|run| run.is_over = true);
    }

    /// How the result of each cell is, in the order of the text.
    pub fn statuses(&self) -> impl Iterator<Item = (CellId, Status)> {
        let mut render = Values::default();
        let mut fresh = BTreeSet::new();
        self.cells.iter().map(move |known| {
            let Known { id, cell, names, run } = known;
            let wanted = if cell.is_on {
                render.run(*id, known.number(), ONCE, names)
            } else {
                render.inputs(*id, ONCE, names).0
            };
            let status = match run {
                None => Status::New,
                Some(run)
                    if !run.is_over
                        && run.code == cell.code
                        && run.inputs == wanted
                        && wanted.values().all(|number| fresh.contains(number)) =>
                {
                    if run.has_failed {
                        Status::Failed
                    } else {
                        fresh.insert(run.number);
                        Status::Fresh
                    }
                }
                Some(_) => Status::Old,
            };
            (*id, status)
        })
    }

    /// The cells that have to run, in their order, so that each result is fresh. Some of them can be
    /// fresh themselves, when another cell has replaced a value of theirs since.
    pub fn due(&self) -> Vec<CellId> {
        let statuses = self.statuses().filter(|(_, status)| *status != Status::Fresh);
        let mut due: BTreeSet<CellId> = statuses.map(|(id, _)| id).collect();
        let on: Vec<_> = self.cells.iter().filter(|known| known.cell.is_on).collect();
        loop {
            let (mut python, mut render) = (self.python.clone(), Values::default());
            let mut givers = BTreeMap::new();
            let mut more = BTreeSet::new();
            for (next, known) in (self.runs + 1..).zip(&on) {
                let is_due = due.contains(&known.id);
                let number = if is_due { next } else { known.number() };
                givers.insert(number, known.id);
                let wanted = render.run(known.id, number, ONCE, &known.names);
                if is_due {
                    let found = python.run(known.id, number, known.since(number), &known.names);
                    let missing = wanted.iter().filter(|(name, run)| found.get(*name) != Some(run));
                    more.extend(missing.filter_map(|(_, run)| givers.get(run)));
                } else if known.run.as_ref().is_none_or(|run| run.inputs != wanted) {
                    more.insert(known.id);
                }
            }
            let count = due.len();
            due.extend(more);
            if due.len() == count {
                let is_due = |known: &&&Known| due.contains(&known.id);
                return on.iter().filter(is_due).map(|known| known.id).collect();
            }
        }
    }
}

/// Takes the cell with the same code out of a list.
fn take(list: &mut VecDeque<Known>, cell: &Cell) -> Option<Known> {
    let place = list.iter().position(|known| known.cell.code == cell.code)?;
    list.remove(place)
}

/// Where the value of a name comes from.
#[derive(Clone, Debug)]
struct Value {
    cell: CellId,
    run: u64,
    is_module: bool,
    /// What happens when something calls the value.
    later: Option<Effect>,
    /// The value that the cell took, if it changed only a part of it.
    before: Option<Box<Self>>,
}

/// The names that a Python knows after some cells.
#[derive(Clone, Debug, Default)]
struct Values {
    names: BTreeMap<String, Value>,
    /// The last import of names that nobody can tell.
    star: Option<u64>,
}

impl Values {
    /// Where a cell gets the value of a name. When the same code only changed a part of the value in
    /// an earlier run, that run does not count, so that the cell can run again.
    fn value(&self, name: &str, cell: CellId, since: u64) -> Option<&Value> {
        let value = self.names.get(name)?;
        let is_again = value.cell == cell && value.run >= since;
        let before = value.before.as_deref().filter(|_| is_again);
        Some(before.unwrap_or(value))
    }

    /// What a cell would take, and the names whose values it would change.
    fn inputs(&self, cell: CellId, since: u64, names: &Names) -> (Inputs, BTreeSet<String>) {
        let mut inputs = Inputs::new();
        let mut changes = names.changes.clone();
        let mut open: Vec<&String> = names.uses.iter().collect();
        let mut seen: BTreeSet<&String> = open.iter().copied().collect();
        while let Some(name) = open.pop() {
            let value = self.value(name, cell, since);
            if let Some(run) = value.map(|value| value.run).or(self.star) {
                inputs.insert(name.clone(), run);
            }
            if let Some(effect) = value.and_then(|value| value.later.as_ref()) {
                let is_outside = |name: &&String| !names.sets.contains(*name);
                changes.extend(effect.changes.iter().filter(is_outside).cloned());
                let uses = effect.uses.iter().filter(is_outside);
                open.extend(uses.filter(|name| seen.insert(name)));
            }
        }
        (inputs, changes)
    }

    /// Takes what a cell gives and returns what it took.
    fn run(&mut self, cell: CellId, run: u64, since: u64, names: &Names) -> Inputs {
        let (inputs, changes) = self.inputs(cell, since, names);
        for name in changes.difference(&names.sets) {
            let old = self.value(name, cell, since);
            if old.is_some_and(|old| old.is_module) {
                continue;
            }
            let later = old.and_then(|old| old.later.clone());
            let before = old.map(|old| Box::new(Value { before: None, ..old.clone() }));
            let value = Value { cell, run, is_module: false, later, before };
            self.names.insert(name.clone(), value);
        }
        for name in &names.sets {
            let is_module = names.modules.contains(name);
            let later = names.later.get(name).cloned();
            let value = Value { cell, run, is_module, later, before: None };
            self.names.insert(name.clone(), value);
        }
        if names.has_star {
            self.star = Some(run);
        }
        inputs
    }
}
