//! Compares the results that count as fresh with a small Python that runs all cells from the top.

use std::collections::BTreeMap;

use proptest::collection::vec;
use proptest::prelude::*;
use wasm_plugin_studio::cells::{Book, CellId, Format, Status};

/// One line of a cell with small numbers in place of names.
#[derive(Clone, Copy, Debug)]
enum Line {
    /// `a = 1`
    New(usize, u8),
    /// `a = f(b, c)`
    From(usize, usize, usize),
    /// `a[0] = f(b)`
    Part(usize, u8, usize),
    /// `if f(b): a = 1`
    Maybe(usize, usize),
    /// `del a`
    Delete(usize),
    /// `a.append(1)`
    Add(usize, u8),
}

const NAMES: [&str; 4] = ["a", "b", "c", "d"];

impl Line {
    fn code(self) -> String {
        match self {
            Self::New(a, number) => format!("{} = {number}", NAMES[a]),
            Self::From(a, b, c) => format!("{} = f({}, {})", NAMES[a], NAMES[b], NAMES[c]),
            Self::Part(a, part, b) => format!("{}[{part}] = f({})", NAMES[a], NAMES[b]),
            Self::Maybe(a, b) => format!("if f({}): {} = 1", NAMES[b], NAMES[a]),
            Self::Delete(a) => format!("del {}", NAMES[a]),
            Self::Add(a, number) => format!("{}.append({number})", NAMES[a]),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Cell {
    lines: Vec<(usize, u8, usize, usize, u8)>,
    shown: usize,
}

impl Cell {
    fn lines(&self) -> impl Iterator<Item = Line> {
        self.lines.iter().map(|&(a, number, b, c, kind)| match kind {
            0..=2 => Line::New(a, number),
            3..=5 => Line::From(a, b, c),
            6..=7 => Line::Part(a, number, b),
            8..=9 => Line::Maybe(a, b),
            10 => Line::Delete(a),
            _ => Line::Add(a, number),
        })
    }

    /// Whether the cell reads a value and changes a part of it, too. The book lets such a cell run
    /// twice, although the second run can give another result.
    fn reads_its_part(&self) -> bool {
        self.lines().any(|line| {
            let Line::Part(part, ..) = line else { return false };
            self.lines().any(|line| match line {
                Line::From(_, b, c) => b == part || c == part,
                Line::Part(_, _, b) | Line::Maybe(_, b) => b == part,
                Line::New(..) | Line::Delete(_) | Line::Add(..) => false,
            })
        })
    }

    fn code(&self) -> String {
        let lines: Vec<_> = self.lines().map(Line::code).collect();
        format!("# %%\n{}\n{}\n", lines.join("\n"), NAMES[self.shown])
    }
}

/// A value is the text of how it came to be, with its parts.
type Value = (String, BTreeMap<u8, String>);
type Python = BTreeMap<usize, Value>;

/// Runs a cell and returns what it shows. An error ends it.
fn run(python: &mut Python, cell: &Cell) -> Result<Value, usize> {
    let read = |python: &Python, name| python.get(&name).cloned().ok_or(name);
    let text = |value: Value| format!("{value:?}");
    for line in cell.lines() {
        match line {
            Line::New(a, number) => {
                python.insert(a, (number.to_string(), BTreeMap::new()));
            }
            Line::From(a, b, c) => {
                let value = text(read(python, b)?) + &text(read(python, c)?);
                python.insert(a, (value, BTreeMap::new()));
            }
            Line::Part(a, part, b) => {
                let value = text((read(python, b)?.0, BTreeMap::new()));
                read(python, a)?;
                python.entry(a).and_modify(|(_, parts)| {
                    parts.insert(part, value);
                });
            }
            Line::Maybe(a, b) => {
                if text(read(python, b)?).len() % 2 == 0 {
                    python.insert(a, ("1".into(), BTreeMap::new()));
                }
            }
            Line::Delete(a) => {
                python.remove(&a).ok_or(a)?;
            }
            Line::Add(a, number) => {
                read(python, a)?;
                python.entry(a).and_modify(|(_, parts)| {
                    let place = 10 + u8::try_from(parts.len()).unwrap_or(u8::MAX);
                    parts.insert(place, number.to_string());
                });
            }
        }
    }
    read(python, cell.shown)
}

/// The first cell gives each name a value, because a render stops at the first error.
fn start() -> Cell {
    let lines = [(0, 0), (1, 1), (2, 2), (3, 3)];
    Cell { lines: lines.map(|(name, number)| (name, number, 0, 0, 0)).to_vec(), shown: 0 }
}

fn cell() -> impl Strategy<Value = Cell> {
    let line = (0..4_usize, 0..3_u8, 0..4_usize, 0..4_usize, 0..13_u8);
    let cell = (vec(line, 0..3), 0..4_usize).prop_map(|(lines, shown)| Cell { lines, shown });
    cell.prop_filter("it reads a value that it changes", |cell| !cell.reads_its_part())
}

#[derive(Clone, Debug)]
enum Step {
    Run(prop::sample::Index),
    RunOld,
    Replace(prop::sample::Index, Cell),
    Insert(prop::sample::Index, Cell),
    Remove(prop::sample::Index),
    Restart,
}

fn step() -> impl Strategy<Value = Step> {
    let index = any::<prop::sample::Index>;
    prop_oneof![
        6 => index().prop_map(Step::Run),
        2 => Just(Step::RunOld),
        2 => (index(), cell()).prop_map(|(at, cell)| Step::Replace(at, cell)),
        1 => (index(), cell()).prop_map(|(at, cell)| Step::Insert(at, cell)),
        1 => index().prop_map(Step::Remove),
        1 => Just(Step::Restart),
    ]
}

/// A book beside the Python that runs its cells, with the last result of each.
struct Session {
    cells: Vec<Cell>,
    book: Book,
    python: Python,
    results: BTreeMap<CellId, Result<Value, usize>>,
}

impl Session {
    fn text(&self) -> String {
        self.cells.iter().map(Cell::code).collect()
    }

    fn run(&mut self, id: CellId) {
        let Some(at) = self.book.cells().position(|(own, _)| own == id) else { return };
        self.book.run(id);
        self.results.insert(id, run(&mut self.python, &self.cells[at]));
    }

    /// Runs the cells that depend on a parameter with another value, as a comparison does. Then
    /// compares their results with the ones of a render that has this value.
    fn compare(&mut self, at: usize, number: u8) -> Result<(), TestCaseError> {
        let mut cells = self.cells.clone();
        cells[at].lines[0].1 = number;
        let ids: Vec<_> = self.book.cells().map(|(id, _)| id).collect();
        let code = |cell: &Cell| cell.code().strip_prefix("# %%\n").unwrap_or_default().to_owned();
        let found = self.book.dependents(ids[at], &code(&cells[at]));
        let mut results = BTreeMap::new();
        for (id, cell) in ids.iter().zip(&cells).filter(|(id, _)| found.cells.contains(id)) {
            self.book.run_with(*id, code(cell));
            results.insert(id, run(&mut self.python, cell));
        }
        let (mut python, mut own) = (Python::new(), Python::new());
        for ((id, cell), before) in ids.iter().zip(&cells).zip(&self.cells) {
            let wanted = run(&mut python, cell);
            if wanted.is_err() {
                break;
            }
            if let Some(result) = results.get(id) {
                prop_assert_eq!(result, &wanted, "{}", self.text());
            }
            if run(&mut own, before) != wanted {
                prop_assert!(found.affected.contains(id), "{}", self.text());
            }
        }
        Ok(())
    }

    fn take(&mut self, step: Step) {
        // The first cell stays.
        let count = self.cells.len() - 1;
        match step {
            Step::Run(at) => {
                let id = self.book.cells().nth(at.index(count + 1)).map(|(id, _)| id);
                if let Some(id) = id {
                    self.run(id);
                }
            }
            Step::RunOld => self.book.due().into_iter().for_each(|id| self.run(id)),
            Step::Replace(at, cell) if count > 0 => self.cells[at.index(count) + 1] = cell,
            Step::Insert(at, cell) => self.cells.insert(at.index(count + 1) + 1, cell),
            Step::Remove(at) if count > 0 => {
                self.cells.remove(at.index(count) + 1);
            }
            Step::Restart => {
                self.python.clear();
                self.book.restart();
            }
            _ => {}
        }
        self.book.update(&self.text());
    }

    /// Compares each fresh result with the one of a render.
    fn check(&self) -> Result<(), TestCaseError> {
        let mut python = Python::new();
        for ((id, status), cell) in self.book.statuses().zip(&self.cells) {
            let wanted = run(&mut python, cell);
            if wanted.is_err() {
                // A render stops here.
                break;
            }
            if status == Status::Fresh {
                prop_assert_eq!(self.results.get(&id), Some(&wanted), "{}", self.text());
            }
        }
        Ok(())
    }
}

proptest! {
    #[test]
    fn a_comparison_has_the_results_of_a_render(
        others in vec(cell(), 1..6),
        at in any::<prop::sample::Index>(),
        name in 0..4_usize,
        numbers in vec(4..9_u8, 1..4),
    ) {
        let mut cells: Vec<_> = std::iter::once(start()).chain(others).collect();
        let at = at.index(cells.len()) + 1;
        cells.insert(at, Cell { lines: vec![(name, 3, 0, 0, 0)], shown: name });
        let text: String = cells.iter().map(Cell::code).collect();
        let book = Book::new(Format::Script, &text);
        let mut session =
            Session { cells, book, python: Python::new(), results: BTreeMap::new() };
        session.take(Step::RunOld);
        let id = session.book.cells().nth(at).map(|(id, _)| id);
        let code = format!("{} = 4\n{0}\n", NAMES[name]);
        let cells = id.map_or_else(Vec::new, |id| session.book.dependents(id, &code).cells);
        for number in numbers {
            session.compare(at, number)?;
        }
        // The last runs have the value of the text again.
        for id in cells {
            session.run(id);
        }
        session.check()?;
        let is_fresh = |(_, status)| status == Status::Fresh;
        prop_assert!(session.book.statuses().all(is_fresh), "{}", session.text());
    }

    #[test]
    fn a_fresh_result_is_the_one_of_a_render(
        others in vec(cell(), 0..5),
        steps in vec(step(), 0..12),
    ) {
        let cells: Vec<_> = std::iter::once(start()).chain(others).collect();
        let text: String = cells.iter().map(Cell::code).collect();
        let book = Book::new(Format::Script, &text);
        let mut session =
            Session { cells, book, python: Python::new(), results: BTreeMap::new() };
        session.take(Step::RunOld);
        for step in steps {
            session.take(step);
            session.check()?;
        }
        session.take(Step::RunOld);
        session.check()?;
        // Only a new Python forgets the names of cells that are gone.
        session.take(Step::Restart);
        session.take(Step::RunOld);
        session.check()?;
        let is_fresh = |(_, status)| status == Status::Fresh;
        prop_assert!(session.book.statuses().all(is_fresh), "{}", session.text());
        prop_assert_eq!(session.book.due(), []);
    }
}
