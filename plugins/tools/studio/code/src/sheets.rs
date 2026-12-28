//! The views below the file, such as `*results*` and `*variables*`.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use text_editor_interface::text::{length, plain_name};
use text_editor_interface::{Line, PictureId, Piece, Tone, View, ViewId, skeleton};

use crate::cells::Format;
use crate::comparison::{Page, lay_out_comparison};
use crate::contents::Part;
use crate::desk::{CellResult, Desk, Entry, Loaded, Reading, Variable};
use crate::kernel::{Picture, Table};
use crate::layout::{GAP, lay_out, lay_out_columns, lay_out_table, line};

/// The item of the line for the rows of a table that are not loaded yet.
pub const MORE: u64 = 1;
/// The item of the last line of an output.
const END: u64 = 1;

/// The heads of the variables with the smallest widths of their columns. The columns then stay in their
/// places when the first variables arrive, and usually also after a run.
const VARIABLE: [(&str, usize); 4] = [("Name", 16), ("Type", 12), ("Size", 10), ("Value", 0)];
/// The width of a value that the kernel has not sent yet.
const VALUE: usize = 24;

/// The kind of a view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sheet {
    /// The results of a script.
    Results,
    /// The variables in the kernel.
    Variables,
    /// The rows of a variable.
    Table,
    /// The inputs of the console with their output.
    Console,
    /// The results for several values of a parameter.
    Comparison,
    /// The output of the last render.
    Render,
    /// The output of the last installation.
    Install,
}

impl Sheet {
    pub const fn id(self) -> ViewId {
        ViewId(self as u32)
    }

    /// Returns the name in the manifest.
    const fn kind(self) -> &'static str {
        match self {
            Self::Results => "results",
            Self::Variables => "variables",
            Self::Table => "table",
            Self::Console => "console",
            Self::Comparison => "compare",
            Self::Render => "render",
            Self::Install => "install",
        }
    }

    pub fn view(self, lines: Vec<Line>) -> View {
        View {
            id: self.id(),
            name: format!("*{}*", self.kind()),
            kind: self.kind().into(),
            status: String::new(),
            is_unfinished: false,
            lines,
            input: None,
        }
    }

    /// Whether the view shows something about a file.
    pub fn has(self, format: Format, desk: &Desk) -> bool {
        match self {
            Self::Results => format == Format::Script && desk.has_run(),
            Self::Variables => desk.has_run(),
            Self::Table => desk.table().is_some(),
            Self::Console => desk.entries().next().is_some(),
            Self::Comparison => desk.has_comparison(),
            Self::Render => !desk.log().is_empty(),
            Self::Install => !desk.install_log().is_empty(),
        }
    }

    /// Returns the item that the view follows while the cursor is not in it.
    pub fn latest(self, desk: &Desk) -> Option<u64> {
        match self {
            Self::Results => desk.latest().map(|cell| cell.0.into()),
            Self::Console => desk.entries().next_back().map(|entry| entry.number),
            // The error is at the end of the output.
            Self::Render | Self::Install => Some(END),
            Self::Variables | Self::Table | Self::Comparison => None,
        }
    }

    /// Returns the lines of the view in a pane with the width `room`. `area` returns the ID of a picture
    /// and its size in cells, or `None` if it cannot be shown. Its other arguments are the maximum width
    /// and whether the result is out of date.
    pub fn lines(
        self,
        desk: &mut Desk,
        room: usize,
        mut area: impl FnMut(&Picture, usize, bool) -> Option<(PictureId, [usize; 2])>,
    ) -> Page {
        match self {
            Self::Results => {
                result_lines(&desk.results(), |own, is_old| area(own, room, is_old)).into()
            }
            Self::Variables => variable_lines(desk, room).into(),
            Self::Table => table_lines(desk.table()).into(),
            Self::Console => console_lines(desk.entries(), |own| area(own, room, false)).into(),
            Self::Comparison => desk.comparison().map_or_default(|comparison| {
                lay_out_comparison(&comparison, room, |own, most| area(own, most, false))
            }),
            Self::Render => log_lines(desk.log()).into(),
            Self::Install => log_lines(desk.install_log()).into(),
        }
    }
}

/// Returns the item of a variable, which stays the same after each run.
pub fn item_of(name: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

/// Returns a line with a title and quiet text after it.
fn title(title: &str, rest: &str) -> Line {
    let title = plain_name(title);
    let start = length(&title) + 2;
    let mut line = line(&title, Tone::Head);
    if !rest.is_empty() {
        line.pieces.push(Piece::new(start, rest, Tone::Quiet));
    }
    line
}

fn result_lines(
    results: &[CellResult<'_>],
    mut area: impl FnMut(&Picture, bool) -> Option<(PictureId, [usize; 2])>,
) -> Vec<Line> {
    let mut lines = Vec::new();
    for result in results {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        let name = result.name.map_or_else(|| format!("Line {}", result.line + 1), str::to_owned);
        let state = match result {
            CellResult { runs: true, .. } => "running",
            CellResult { is_old: true, .. } => "outdated",
            _ => "",
        };
        let mut own = lay_out(&result.contents.parts, |picture| area(picture, result.is_old));
        if result.is_folded {
            let count = own.len();
            let lines = if count == 1 { "line" } else { "lines" };
            own = vec![line(&format!("Folded, {count} {lines}"), Tone::Quiet)];
        }
        if result.is_old {
            own.iter_mut().flat_map(|line| &mut line.pieces).for_each(|own| own.tone = Tone::Quiet);
        }
        let item = Some(result.cell.0.into());
        let own = [title(&name, state)].into_iter().chain(own);
        lines.extend(own.map(|line| Line { item, ..line }));
    }
    lines
}

fn variable_lines(desk: &Desk, room: usize) -> Vec<Line> {
    let (variables, others) = (desk.variables(), desk.others());
    let widths = VARIABLE.map(|(_, width)| width);
    let heads = vec![VARIABLE.map(|(head, _)| head.to_owned()).into()];
    match desk.reading() {
        Reading::Pending => {
            let mut lines = lay_out_columns(&Table { heads, ..Table::default() }, &widths);
            let mut start = 0;
            let columns = widths.map(|width| {
                let own =
                    (start, if width > 0 { width } else { VALUE.min(room.saturating_sub(start)) });
                start += width + GAP;
                own
            });
            lines.extend(skeleton::lines(&columns, skeleton::ROWS));
            return lines;
        }
        Reading::Failed => {
            return vec![line("The variables are unknown until the next run", Tone::Quiet)];
        }
        Reading::Done if variables.is_empty() => return vec![line("No variables", Tone::Quiet)],
        Reading::Done => {}
    }
    let row =
        |own: &Variable| [&own.name, &own.kind, &own.size, &own.value].map(Clone::clone).into();
    let rows = variables.iter().map(row).collect();
    let mut lines = lay_out_columns(&Table { heads, rows, ..Table::default() }, &widths);
    for (line, variable) in lines.iter_mut().skip(1).zip(variables) {
        line.item = Some(item_of(&variable.name));
    }
    if others > 0 {
        let variables = if others == 1 { "variable" } else { "variables" };
        lines.push(line(&format!("{others} more {variables}"), Tone::Quiet));
    }
    lines
}

fn table_lines(loaded: Option<&Loaded>) -> Vec<Line> {
    let Some(loaded) = loaded else {
        return vec![line("No table", Tone::Quiet)];
    };
    let Loaded { name, table, count, is_old } = loaded;
    let rows = if *count == 1 { "row" } else { "rows" };
    let mut lines = vec![title(name, &format!("{count} {rows}"))];
    lines.extend(lay_out_table(table));
    let first = table.rows.len();
    let (note, item) = if *is_old {
        lines[1..]
            .iter_mut()
            .flat_map(|line| &mut line.pieces)
            .for_each(|own| own.tone = Tone::Quiet);
        ("These rows are from before the last run. RET loads them again".into(), Some(MORE))
    } else if first >= *count {
        return lines;
    } else if loaded.is_full() {
        (format!("The first {first} of {count} rows. The table is too large to load more"), None)
    } else {
        (format!("The first {first} of {count} rows. RET loads more"), Some(MORE))
    };
    lines.push(Line { item, ..line(&note, Tone::Quiet) });
    lines
}

fn log_lines(log: &str) -> Vec<Line> {
    if log.is_empty() {
        return vec![line("No output", Tone::Quiet)];
    }
    let part = |text: &str| Part::Line { text: text.into(), tone: Tone::Plain };
    let mut lines = lay_out(&log.lines().map(part).collect::<Vec<_>>(), |_| None);
    if let Some(last) = lines.last_mut() {
        last.item = Some(END);
    }
    lines
}

fn console_lines<'a>(
    entries: impl Iterator<Item = Entry<'a>>,
    mut area: impl FnMut(&Picture) -> Option<(PictureId, [usize; 2])>,
) -> Vec<Line> {
    let mut lines = Vec::new();
    for Entry { number, code, contents } in entries {
        let code = code.lines().enumerate().map(|(index, code)| {
            let mut own = line(if index == 0 { ">>>" } else { "..." }, Tone::Quiet);
            own.pieces.push(Piece::new(4, code, Tone::Plain));
            own
        });
        let parts = contents.map_or(&[][..], |contents| &contents.parts);
        let own = code.chain(lay_out(parts, &mut area));
        lines.extend(own.map(|line| Line { item: Some(number), ..line }));
    }
    if lines.is_empty() {
        lines.push(line("No inputs", Tone::Quiet));
    }
    lines
}
