use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::change::{Changes, add};
use super::names::{Effect, Names, names};
use super::split::{Cell, Format, cells};

/// Maximum number of deleted cells that are kept, so that an undo can restore them.
const GONE: usize = 100;

/// The ID of a cell, which does not change when its code or its position does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CellId(pub u32);

/// The state of the result of a cell, compared with a new Python that runs all cells in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The cell has not run yet.
    New,
    Fresh,
    /// The cell failed, and a new run would fail again.
    Failed,
    Old,
}

/// For each name that a cell used, the number of the run that assigned the value.
type Inputs = BTreeMap<String, u64>;

#[derive(Clone, Debug)]
struct Run {
    number: u64,
    /// The first of the consecutive runs with the same code.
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
    fn since(&self, number: u64, code: &str) -> u64 {
        let same = self.run.as_ref().filter(|run| !run.is_over && run.code == code);
        same.map_or(number, |run| run.since)
    }
}

/// The cells that must run again for other code of a cell, in the order of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependents {
    /// All cells. Some of them only make a value again, because another one changes it in place.
    pub cells: Vec<CellId>,
    /// The cells that can have another result.
    pub affected: Vec<CellId>,
}

/// The ID for code that is not in the text. No cell has it.
const OUTSIDE: CellId = CellId(0);

/// The number of a run that did not happen.
const NEVER: u64 = 0;

/// A number after all runs, because a render never repeats a cell.
const ONCE: u64 = u64::MAX;

/// The cells of a file and their runs.
///
/// The book does not store results. It computes which of them a render would return again.
#[derive(Clone, Debug)]
pub struct Book {
    format: Format,
    cells: Vec<Known>,
    /// The deleted cells with a run, with the latest at the end.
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

    /// Whether the text has a cell, or can have it again after an undo.
    pub fn has(&self, id: CellId) -> bool {
        self.cells.iter().chain(&self.gone).any(|known| known.id == id)
    }

    /// The cell with a line of the text.
    pub fn at(&self, line: usize) -> Option<CellId> {
        self.cells.iter().find(|known| known.cell.lines.contains(&line)).map(|known| known.id)
    }

    /// Parses the text again after a change. A cell keeps its ID as long as it can be found.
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

        // Cells with the same code are matched first, and then the others in their order.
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

    /// Records that a cell starts to run with its current code.
    pub fn run(&mut self, id: CellId) {
        let cell = self.cells().find(|(own, _)| *own == id);
        if let Some(code) = cell.map(|(_, cell)| cell.code.clone()) {
            self.run_with(id, code);
        }
    }

    /// Records that a cell starts to run with other code than the one in the text.
    pub fn run_with(&mut self, id: CellId, code: String) {
        let Some(known) = self.cells.iter_mut().find(|known| known.id == id) else { return };
        self.runs += 1;
        let (number, since) = (self.runs, known.since(self.runs, &code));
        let own = (known.cell.code != code).then(|| names(&code));
        let inputs = self.python.run(id, number, since, own.as_ref().unwrap_or(&known.names));
        known.run = Some(Run { number, since, code, inputs, is_over: false, has_failed: false });
    }

    /// Records that code runs that is not in the text.
    pub fn run_outside(&mut self, code: &str) {
        self.runs += 1;
        self.python.run(OUTSIDE, self.runs, self.runs, &names(code));
    }

    /// Returns the cells that must run again if a cell has other code. This does not depend on the
    /// runs so far.
    pub fn dependents(&self, id: CellId, code: &str) -> Dependents {
        let mut book = self.clone();
        book.restart();
        book.python.is_exact = true;
        for known in self.cells.iter().filter(|known| known.cell.is_on) {
            book.run(known.id);
        }
        if let Some(known) = book.cells.iter_mut().find(|known| known.id == id) {
            code.clone_into(&mut known.cell.code);
            known.names = names(code);
        }
        let cells = book.due();
        let old =
            book.statuses().filter(|(id, status)| *status != Status::Fresh && cells.contains(id));
        Dependents { affected: old.map(|(id, _)| id).collect(), cells }
    }

    /// Records that the last run of a cell failed.
    pub fn fail(&mut self, id: CellId) {
        let mut known = self.cells.iter_mut().chain(&mut self.gone);
        if let Some(run) = known.find(|known| known.id == id).and_then(|known| known.run.as_mut()) {
            run.has_failed = true;
        }
    }

    /// Records that a new Python starts, without any names.
    pub fn restart(&mut self) {
        self.python = Values::default();
        let known = self.cells.iter_mut().chain(&mut self.gone);
        known.filter_map(|known| known.run.as_mut()).for_each(|run| run.is_over = true);
    }

    /// Returns the status of each cell, in the order of the text.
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

    /// Returns the cells that must run so that every result is fresh, in the order of the text. Some
    /// of them can be fresh, because another cell has replaced one of their values since.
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
                    let found = python.run(
                        known.id,
                        number,
                        known.since(number, &known.cell.code),
                        &known.names,
                    );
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

/// The origin of the value of a name.
#[derive(Clone, Debug)]
struct Value {
    cell: CellId,
    run: u64,
    is_module: bool,
    /// The effect of a call of the value.
    later: Option<Effect>,
    /// The earlier value, if the cell only changed it in place and can do this again.
    before: Option<Box<Self>>,
}

/// The names that are defined in a Python after some cells.
#[derive(Clone, Debug, Default)]
struct Values {
    names: BTreeMap<String, Value>,
    /// The last run with a wildcard import, whose names are unknown.
    star: Option<u64>,
    /// Whether a cell needs a new value for each change in place, even if a second change does not
    /// have an effect.
    is_exact: bool,
}

impl Values {
    /// Returns the origin of the value that a cell uses. An earlier run of the same code that changed
    /// the value in place does not count if the cell can do this again.
    fn value(&self, name: &str, cell: CellId, since: u64) -> Option<&Value> {
        let value = self.names.get(name)?;
        // A second import returns the same module, so another setting does not need one.
        let is_again = value.cell == cell && (value.run >= since || value.is_module);
        let before = value.before.as_deref().filter(|_| is_again);
        Some(before.unwrap_or(value))
    }

    /// Returns the inputs of a cell, and the names whose values it would change.
    fn inputs(&self, cell: CellId, since: u64, names: &Names) -> (Inputs, Changes) {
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
                for (name, change) in effect.changes.iter().filter(|(name, _)| is_outside(name)) {
                    add(&mut changes, name, *change);
                }
                let uses = effect.uses.iter().filter(is_outside);
                open.extend(uses.filter(|name| seen.insert(name)));
            }
        }
        (inputs, changes)
    }

    /// Stores the values that a cell assigns, and returns its inputs.
    fn run(&mut self, cell: CellId, run: u64, since: u64, names: &Names) -> Inputs {
        let (inputs, changes) = self.inputs(cell, since, names);
        for (name, change) in changes.iter().filter(|(name, _)| !names.sets.contains(*name)) {
            let old = self.value(name, cell, since);
            let is_module = old.is_some_and(|old| old.is_module);
            if !(if is_module { change.of_module } else { change.of_value }) {
                continue;
            }
            let later = old.and_then(|old| old.later.clone());
            let is_repeatable = is_module || !change.adds_up && !self.is_exact;
            let before = old.filter(|_| is_repeatable);
            let before = before.map(|old| Box::new(Value { before: None, ..old.clone() }));
            self.names.insert(name.clone(), Value { cell, run, is_module, later, before });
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
