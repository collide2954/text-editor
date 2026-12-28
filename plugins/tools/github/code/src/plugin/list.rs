//! The list with the issues, the pull requests or the CI runs of a repository.

use text_editor_interface::clock::Clock;
use text_editor_interface::http::Url;
use text_editor_interface::text::{cut, length, plain_name};
use text_editor_interface::{
    FromPlugin, Line, Mirror, Piece, Tone, View, ViewId, cell, keys, skeleton,
};

use crate::model::{Entry, Outcome, Run, State, duration};
use crate::remote::Repository;

pub const VIEW: ViewId = ViewId(1);
/// The number of cells before the first column, and between two columns.
pub const INDENT: usize = 2;
pub const GAP: usize = 2;
const LONGEST_NAME: usize = 18;
/// The number of cells that a title always has.
const SHORTEST_TITLE: usize = 20;

/// The keys above the list with their actions.
const KEYS: [(&str, &str); 12] = [
    ("RET", "open"),
    ("p", "pull requests"),
    ("i", "issues"),
    ("r", "CI runs"),
    ("s", "open, closed or all"),
    ("/", "search"),
    ("#", "open a number"),
    ("+", "new issue"),
    ("m", "more entries"),
    ("g", "read again"),
    ("b", "browser"),
    ("w", "report the end of a run"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pulls,
    Issues,
    Runs,
}

impl Kind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pulls => "pull requests",
            Self::Issues => "issues",
            Self::Runs => "CI runs",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Open,
    Closed,
    All,
    Failed,
}

impl Filter {
    /// Returns the first filter of a kind of list.
    pub const fn first(kind: Kind) -> Self {
        match kind {
            Kind::Runs => Self::All,
            _ => Self::Open,
        }
    }

    pub const fn next(self, kind: Kind) -> Self {
        match (kind, self) {
            (Kind::Runs, Self::All) => Self::Failed,
            (Kind::Runs, _) | (_, Self::Closed) => Self::All,
            (_, Self::Open) => Self::Closed,
            _ => Self::Open,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Open => "open ",
            Self::Closed => "closed ",
            Self::All => "",
            Self::Failed => "failed ",
        }
    }
}

/// The part of a repository that a list shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub repository: Repository,
    pub kind: Kind,
    pub filter: Filter,
    pub search: String,
}

impl Query {
    pub const fn new(repository: Repository, kind: Kind) -> Self {
        Self { repository, kind, filter: Filter::first(kind), search: String::new() }
    }

    /// Returns the description, such as `open issues with "font"`.
    fn describe(&self) -> String {
        let search = match self.search.as_str() {
            "" => String::new(),
            text => format!(" with {text:?}"),
        };
        format!("{}{}{search}", self.filter.name(), self.kind.name())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Thread(Entry),
    Run(Run),
}

impl Row {
    /// Returns the number of an issue or a pull request, or the ID of a run.
    pub const fn item(&self) -> u64 {
        match self {
            Self::Thread(entry) => entry.number,
            Self::Run(run) => run.id,
        }
    }
}

#[derive(Debug)]
pub struct List {
    pub query: Query,
    /// The entries, or `None` before the answer of GitHub.
    pub rows: Option<Vec<Row>>,
    /// The address of the entries after the last row.
    pub next: Option<Url>,
    mirror: Mirror,
}

impl List {
    pub fn new(query: Query) -> Self {
        Self { query, rows: None, next: None, mirror: Mirror::default() }
    }

    /// Changes the entries, and keeps the view.
    pub fn fill(&mut self, rows: Vec<Row>, next: Option<Url>) {
        (self.rows, self.next) = (Some(rows), next);
    }

    pub fn row(&self, item: Option<u64>) -> Option<&Row> {
        self.rows.iter().flatten().find(|row| Some(row.item()) == item)
    }

    /// Whether the list has a run that continues.
    pub fn has_active_run(&self) -> bool {
        self.rows
            .iter()
            .flatten()
            .any(|row| matches!(row, Row::Run(run) if !run.outcome().is_over()))
    }

    /// Forgets the view, because another window does not have it.
    pub fn forget(&mut self) {
        self.mirror = Mirror::default();
    }

    /// Returns the messages that show the present state in a window with this width.
    pub fn draw(&mut self, clock: &Clock, width: usize) -> Vec<FromPlugin> {
        let mut lines = keys::lines(&KEYS, width);
        lines.push(Line::default());
        let first = lines.len();
        lines.extend(self.lines(clock, width));
        let note = match (&self.next, &self.rows) {
            (_, Some(rows)) if rows.is_empty() => format!("There are no {}", self.query.describe()),
            (Some(_), Some(_)) => "m adds the next entries".into(),
            _ => String::new(),
        };
        if !note.is_empty() {
            let pieces = vec![Piece::new(INDENT, note, Tone::Quiet)];
            lines.push(Line { pieces, ..Line::default() });
        }
        let view = View {
            id: VIEW,
            name: "*github*".into(),
            kind: "github".into(),
            status: format!("{}, {}", self.query.repository, self.query.describe()),
            is_unfinished: false,
            lines,
            input: None,
        };
        let mut messages = self.mirror.update(view);
        if matches!(&*messages, [FromPlugin::Open(_)]) {
            let line = u32::try_from(first).unwrap_or(0);
            messages.push(FromPlugin::Go { view: VIEW, line, cell: cell(INDENT) });
        }
        messages
    }

    fn lines(&self, clock: &Clock, width: usize) -> Vec<Line> {
        let Some(own) = &self.rows else { return bars(self.query.kind, width) };
        let now = clock.now();
        let rows: Vec<_> = own
            .iter()
            .map(|row| match row {
                Row::Thread(entry) => thread(entry, clock),
                Row::Run(run) => ci_run(run, clock, now),
            })
            .collect();
        table(&rows, width)
            .into_iter()
            .zip(own)
            .map(|(line, row)| Line { item: Some(row.item()), ..line })
            .collect()
    }
}

/// The columns of a row. The title gets the cells that the others leave.
struct Columns {
    /// The columns before the title.
    before: Vec<(String, Tone)>,
    title: (String, Tone),
    /// The dimmed words after the title, if there is space for them.
    note: String,
    after: Vec<String>,
}

fn thread(entry: &Entry, clock: &Clock) -> Columns {
    let tone = if entry.state.is_open() { Tone::Plain } else { Tone::Quiet };
    let state = if entry.state == State::Open { "" } else { entry.state.name() };
    Columns {
        before: vec![(format!("#{}", entry.number), Tone::Quiet), (state.into(), Tone::Quiet)],
        title: (plain_name(&entry.title), tone),
        note: plain_name(&entry.labels.join(", ")),
        after: vec![plain_name(&entry.author), clock.when(entry.updated)],
    }
}

/// Returns the tone for the result of a CI run.
pub const fn tone(outcome: Outcome) -> Tone {
    match outcome {
        Outcome::Failed => Tone::Wrong,
        Outcome::Waiting | Outcome::Running | Outcome::Blocked => Tone::New,
        Outcome::Passed | Outcome::Canceled | Outcome::Skipped => Tone::Quiet,
    }
}

fn ci_run(run: &Run, clock: &Clock, now: i64) -> Columns {
    let outcome = run.outcome();
    Columns {
        before: vec![(outcome.name().into(), tone(outcome))],
        title: (plain_name(run.title()), Tone::Plain),
        note: String::new(),
        after: vec![
            plain_name(run.workflow()),
            plain_name(run.branch()),
            clock.when(run.created_at),
            duration(run.duration(now)),
        ],
    }
}

/// The first cell and the width of each column. One without a width takes no space.
struct Layout {
    before: Vec<(usize, usize)>,
    title: (usize, usize),
    after: Vec<(usize, usize)>,
}

impl Layout {
    /// Places columns with these widths in a window.
    fn new(before: &[usize], after: &[usize], width: usize) -> Self {
        let used = |columns: &[usize]| -> usize {
            columns.iter().filter(|cells| **cells > 0).map(|cells| cells + GAP).sum()
        };
        let place = |mut at: usize, columns: &[usize]| {
            let place = |cells: &usize| {
                let start = at;
                at += if *cells > 0 { cells + GAP } else { 0 };
                (start, *cells)
            };
            columns.iter().map(place).collect()
        };
        let mut after = after.to_vec();
        let start = INDENT + used(before);
        // In a narrow window, the title is worth more than the columns after it.
        while start + SHORTEST_TITLE + used(&after) > width
            && let Some(column) = after.iter_mut().find(|cells| **cells > 0)
        {
            *column = 0;
        }
        let end = width.saturating_sub(used(&after)).max(start + SHORTEST_TITLE);
        Self {
            before: place(INDENT, before),
            title: (start, end - start),
            after: place(end + GAP, &after),
        }
    }
}

/// Returns the bars for a list that is still loading, in the usual columns of its kind.
fn bars(kind: Kind, width: usize) -> Vec<Line> {
    let layout = match kind {
        Kind::Runs => Layout::new(&[7], &[12, 14, 5, 7], width),
        Kind::Pulls | Kind::Issues => Layout::new(&[5], &[12, 5], width),
    };
    let columns = [layout.before, vec![layout.title], layout.after].concat();
    skeleton::lines(&columns, skeleton::ROWS)
}

/// Returns a line for each row. A column that is empty in all rows takes no space.
fn table(rows: &[Columns], width: usize) -> Vec<Line> {
    let widest = |text: &dyn Fn(&Columns) -> Option<usize>| {
        rows.iter().filter_map(text).max().unwrap_or(0).min(LONGEST_NAME)
    };
    let count = |of: fn(&Columns) -> usize| rows.iter().map(of).max().unwrap_or(0);
    let before: Vec<_> = (0..count(|row| row.before.len()))
        .map(|index| widest(&|row| row.before.get(index).map(|(text, _)| length(text))))
        .collect();
    let after: Vec<_> = (0..count(|row| row.after.len()))
        .map(|index| widest(&|row| row.after.get(index).map(|text| length(text))))
        .collect();
    let Layout { before, title: (start, space), after } = Layout::new(&before, &after, width);
    let end = start + space;
    let line = |row: &Columns| {
        let columns = row.before.iter().zip(&before).filter(|(_, (_, cells))| *cells > 0);
        let mut pieces: Vec<_> = columns
            .map(|((text, tone), (at, cells))| Piece::new(*at, cut(text, *cells), *tone))
            .collect();
        let title = cut(&row.title.0, space);
        let note = start + length(&title) + GAP;
        pieces.push(Piece::new(start, title, row.title.1));
        if !row.note.is_empty() && note + 4 <= end {
            pieces.push(Piece::new(note, cut(&row.note, end - note), Tone::Quiet));
        }
        let columns = row.after.iter().zip(&after).filter(|(_, (_, cells))| *cells > 0);
        pieces.extend(
            columns.map(|(text, (at, cells))| Piece::new(*at, cut(text, *cells), Tone::Quiet)),
        );
        pieces.retain(|piece| !piece.text.is_empty());
        Line { pieces, ..Line::default() }
    };
    rows.iter().map(line).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_list_explains_each_of_its_keys() {
        let own = super::super::tests::keys_of("github");
        assert_eq!(own, super::KEYS.map(|(key, _)| key));
    }
}
