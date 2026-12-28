//! The views with the list of the references, the problems of the library, and one reference.

use text_editor_interface::text::{cut, length, plain, plain_name, wrap};
use text_editor_interface::{
    FromPlugin, Line, Mirror, Piece, Tone, View, ViewId, cell, keys, skeleton,
};

use crate::check::Duplicates;
use crate::collection::{Collection, Order, Problems, authors, line};
use crate::library::Field;

pub const LIST: ViewId = ViewId(1);
pub const PROBLEMS: ViewId = ViewId(2);
pub const DETAILS: ViewId = ViewId(3);

/// The number of cells before the first column.
const INDENT: usize = 2;
/// The number of cells between two columns.
const GAP: usize = 2;
const AUTHOR: usize = 22;
const YEAR: usize = 4;
/// The number of cells before the value of a field.
const VALUE: usize = 24;
/// The maximum number of cells of a line of text.
const WIDEST: usize = 100;
/// The maximum number of rows, so that a key reacts at once also in a large library.
const MOST_ROWS: usize = 5000;
/// The maximum number of lines of one field.
const MOST_LINES: usize = 400;

/// The keys above the list with their actions.
const LIST_KEYS: [(&str, &str); 6] = [
    ("RET", "show all fields"),
    ("o", "open the PDF"),
    ("/", "filter"),
    ("s", "sort by the next column"),
    ("g", "read the library again"),
    ("q", "close this list"),
];
/// The keys above the problems with their actions.
const PROBLEM_KEYS: [(&str, &str); 4] = [
    ("RET", "show all fields"),
    ("o", "open the PDF"),
    ("g", "read the library again"),
    ("q", "close this list"),
];

/// The views that are open.
#[derive(Debug, Default)]
pub struct Views {
    pub list: Option<List>,
    pub problems: Option<Mirror>,
    /// The index of the reference in the pane.
    details: Option<usize>,
    pub width: usize,
}

/// The state of the list.
#[derive(Debug, Default)]
pub struct List {
    pub filter: String,
    pub order: Order,
    mirror: Mirror,
}

impl Views {
    /// Returns the messages that bring all views to the state of a library. Without one, the views show
    /// bars, because the plugin is still reading it.
    pub fn draw(&mut self, own: Option<&Collection>) -> Vec<FromPlugin> {
        let mut messages = self.draw_list(own);
        if let Some(mirror) = &mut self.problems {
            let (status, mut lines) =
                own.map_or_else(|| (String::new(), unread_problems(self.width)), problems);
            let mut all = head(&PROBLEM_KEYS, own, self.width);
            all.append(&mut lines);
            messages.extend(update(mirror, view(PROBLEMS, "endnote-check", status, all)));
        }
        messages
    }

    pub fn draw_list(&mut self, own: Option<&Collection>) -> Vec<FromPlugin> {
        let width = self.width;
        let Some(List { filter, order, mirror }) = &mut self.list else { return Vec::new() };
        let (status, mut lines) = own.map_or_else(
            || (String::new(), unread_rows(*order, width)),
            |own| rows(own, filter, *order, width),
        );
        let mut all = head(&LIST_KEYS, own, width);
        all.append(&mut lines);
        update(mirror, view(LIST, "endnote", status, all))
    }

    /// Returns the messages that show all fields of a reference in the pane.
    pub fn show_details(&mut self, own: &Collection, index: usize) -> Vec<FromPlugin> {
        self.details = Some(index);
        let mut messages = self.draw_details(own);
        messages.push(FromPlugin::Peek { view: DETAILS });
        messages
    }

    pub fn draw_details(&self, own: &Collection) -> Vec<FromPlugin> {
        let Some(index) = self.details else { return Vec::new() };
        let lines = details(own, index, self.width);
        if lines.is_empty() {
            return Vec::new();
        }
        let status = own.keys[index].clone();
        vec![FromPlugin::OpenBelow(view(DETAILS, "endnote-reference", status, lines))]
    }

    /// Forgets what the last window shows, and returns the messages for a new one.
    pub fn show_again(&mut self, own: Option<&Collection>) -> Vec<FromPlugin> {
        if let Some(list) = &mut self.list {
            list.mirror = Mirror::default();
        }
        self.problems = self.problems.take().map(|_| Mirror::default());
        let mut messages = self.draw(own);
        messages.extend(own.map_or_default(|own| self.draw_details(own)));
        messages
    }

    pub fn close(&mut self, view: ViewId) {
        match view {
            LIST => self.list = None,
            PROBLEMS => self.problems = None,
            _ => self.details = None,
        }
    }

    /// Whether a list of references is open.
    pub const fn is_open(&self) -> bool {
        self.list.is_some() || self.problems.is_some()
    }
}

fn view(id: ViewId, kind: &str, status: String, lines: Vec<Line>) -> View {
    let (name, kind) = (format!("*{kind}*"), kind.to_owned());
    View { id, name, kind, status, is_unfinished: false, lines, input: None }
}

/// Returns the messages for a new state of a view. The cursor of a new view is at the first reference.
fn update(mirror: &mut Mirror, view: View) -> Vec<FromPlugin> {
    let had_item =
        mirror.view().is_some_and(|old| old.lines.iter().any(|line| line.item.is_some()));
    let first = view.lines.iter().position(|line| line.item.is_some());
    let id = view.id;
    let mut messages = mirror.update(view);
    if let Some(Ok(line)) = first.filter(|_| !had_item).map(u32::try_from) {
        messages.push(FromPlugin::Go { view: id, line, cell: cell(INDENT) });
    }
    messages
}

/// Returns the names of the columns and the bars of a list whose library is not read yet.
fn unread_rows(order: Order, width: usize) -> Vec<Line> {
    let columns = columns(width);
    let mut lines = vec![heads(&columns, order)];
    lines.extend(skeleton::lines(&columns, skeleton::ROWS));
    lines
}

/// The same for the problems of a library.
fn unread_problems(width: usize) -> Vec<Line> {
    let year = INDENT + AUTHOR + GAP;
    let title = year + 2 * (YEAR + GAP);
    let space = width.saturating_sub(title + 1).min(WIDEST);
    let columns = [(INDENT, AUTHOR), (year, YEAR), (year + YEAR + GAP, YEAR), (title, space)];
    let mut lines = vec![text(INDENT, "Duplicates", Tone::Head)];
    lines.extend(skeleton::lines(&columns, skeleton::ROWS));
    lines
}

/// Returns the lines with the keys, and a note about the library.
fn head(keys: &[(&str, &str)], own: Option<&Collection>, width: usize) -> Vec<Line> {
    let mut lines = keys::lines(keys, width);
    lines.push(Line::default());
    if let Some(note) = own.and_then(|own| own.library.note.as_ref()) {
        lines.push(text(INDENT, note, Tone::Wrong));
        lines.push(Line::default());
    }
    lines
}

fn text(start: usize, text: &str, tone: Tone) -> Line {
    Line { pieces: vec![Piece::new(start, text, tone)], ..Line::default() }
}

fn count(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

/// Returns the first cells and the widths of the author, the year, the title and the journal.
fn columns(width: usize) -> [(usize, usize); 4] {
    let journal = if width >= 100 { 28 } else { 18 };
    let year = INDENT + AUTHOR + GAP;
    let title = year + YEAR + GAP;
    let space = width.saturating_sub(title + GAP + journal + 1).max(20);
    [(INDENT, AUTHOR), (year, YEAR), (title, space), (title + space + GAP, journal)]
}

/// Returns the line with the names of the columns.
fn heads(columns: &[(usize, usize); 4], order: Order) -> Line {
    let names = [
        ("Author", Order::Author),
        ("Year", Order::Year),
        ("Title", Order::Title),
        ("Journal or book", Order::Journal),
    ];
    let head = |((cell, _), (name, own)): (&(usize, usize), (&str, Order))| {
        Piece::new(*cell, name, if own == order { Tone::Head } else { Tone::Quiet })
    };
    Line { pieces: columns.iter().zip(names).map(head).collect(), ..Line::default() }
}

/// Returns the text for the mode line and the rows of the references.
fn rows(own: &Collection, filter: &str, order: Order, width: usize) -> (String, Vec<Line>) {
    let found = own.find(filter, order);
    let columns = columns(width);
    let [_, (year, _), (title, space), (last, journal)] = columns;
    let mut lines = vec![heads(&columns, order)];
    for index in found.iter().take(MOST_ROWS) {
        let reference = &own.library.references[*index];
        let pieces = [
            (INDENT, cut(&authors(reference), AUTHOR), Tone::Plain),
            (year, reference.year().unwrap_or_default().to_owned(), Tone::Quiet),
            (title, cut(&line(reference, Field::Title), space), Tone::Plain),
            (last, cut(&line(reference, Field::Journal), journal), Tone::Quiet),
        ];
        let pieces = pieces.into_iter().filter(|(_, text, _)| !text.is_empty());
        let pieces = pieces.map(|(cell, text, tone)| Piece::new(cell, text, tone)).collect();
        lines.push(Line { pieces, item: u64::try_from(*index).ok(), strip: None });
    }
    if let Some(more) = found.len().checked_sub(MOST_ROWS).filter(|more| *more > 0) {
        let note = format!("{} not in this list. A filter finds them", count(more, "reference"));
        lines.push(text(INDENT, &note, Tone::Quiet));
    }
    let name = plain_name(&own.library.name);
    let all = own.library.references.len();
    let status = if filter.is_empty() {
        format!("{name}, {}", count(all, "reference"))
    } else {
        lines.extend(found.is_empty().then(|| text(INDENT, "No reference matches", Tone::Quiet)));
        format!("{name}, {} of {}: {}", found.len(), count(all, "reference"), plain_name(filter))
    };
    (status, lines)
}

/// Returns the text for the mode line, the duplicates and the references without necessary fields.
fn problems(own: &Collection) -> (String, Vec<Line>) {
    let references = &own.library.references;
    let row = |index: usize, detail: &str| {
        let reference = &references[index];
        let pieces = [
            (INDENT, cut(&authors(reference), AUTHOR), Tone::Plain),
            (INDENT + AUTHOR + GAP, reference.year().unwrap_or_default().to_owned(), Tone::Quiet),
            (INDENT + AUTHOR + YEAR + 2 * GAP, format!("{:4}", reference.number), Tone::Quiet),
            (INDENT + AUTHOR + 2 * YEAR + 4 * GAP, line(reference, Field::Title), Tone::Plain),
        ];
        let pieces = pieces.into_iter().map(|(cell, text, tone)| Piece::new(cell, text, tone));
        let mut pieces: Vec<_> = pieces.filter(|piece| !piece.text.is_empty()).collect();
        if !detail.is_empty() {
            let end =
                pieces.last().map_or(0, |piece| usize::from(piece.cell) + length(&piece.text));
            pieces.push(Piece::new(end + GAP, detail, Tone::Wrong));
        }
        Line { pieces, item: u64::try_from(index).ok(), strip: None }
    };
    let Problems { duplicates: groups, incomplete } = own.problems();
    let mut lines = vec![text(INDENT, "Duplicates", Tone::Head)];
    for Duplicates { references, has_same_doi } in groups {
        let reason = if *has_same_doi { "The same DOI" } else { "Similar titles, the same year" };
        lines.push(text(INDENT, reason, Tone::Quiet));
        lines.extend(references.iter().map(|index| row(*index, "")));
        lines.push(Line::default());
    }
    if groups.is_empty() {
        lines.extend([text(INDENT, "None", Tone::Quiet), Line::default()]);
    }
    lines.push(text(INDENT, "Missing details", Tone::Head));
    for (index, fields) in incomplete.iter().take(MOST_ROWS) {
        let names: Vec<_> = fields.iter().map(|own| own.label(&references[*index])).collect();
        lines.push(row(*index, &format!("without {}", names.join(", ").to_lowercase())));
    }
    if incomplete.is_empty() {
        lines.push(text(INDENT, "None", Tone::Quiet));
    }
    let name = plain_name(&own.library.name);
    let groups = count(groups.len(), "duplicate");
    (format!("{name}, {groups}, {} with missing details", incomplete.len()), lines)
}

/// Returns the lines for all fields of a reference.
fn details(own: &Collection, index: usize, width: usize) -> Vec<Line> {
    let (Some(reference), Some(key)) = (own.library.references.get(index), own.keys.get(index))
    else {
        return Vec::new();
    };
    let space = width.saturating_sub(VALUE + 1).clamp(20, WIDEST);
    let mut lines = Vec::new();
    let mut add = |name: &str, value: &str| {
        let mut start = Some(Piece::new(INDENT, name, Tone::Quiet));
        for line in wrap(&plain(value), space).into_iter().take(MOST_LINES) {
            let pieces = start.take().into_iter().chain([Piece::new(VALUE, line, Tone::Plain)]);
            lines.push(Line { pieces: pieces.collect(), ..Line::default() });
        }
    };
    add("Key", key);
    add("Type", &reference.kind);
    // The long texts are at the end.
    let is_long =
        |field: &Field| matches!(field, Field::Abstract | Field::Notes | Field::ResearchNotes);
    let (long, short): (Vec<_>, Vec<_>) = reference.values().partition(|(field, _)| is_long(field));
    for (field, value) in &short {
        add(field.label(reference), value);
    }
    for file in &reference.files {
        add("Attached file", file.last().map_or("", String::as_str));
    }
    for (field, value) in &long {
        add(field.label(reference), value);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the keys of the commands for a kind of view.
    fn keys(kind: &str) -> Vec<String> {
        let manifest = include_str!("../../../plugin.toml");
        let commands = manifest.split("[[command]]").skip(1);
        let own = commands.filter(|command| {
            let views = command.lines().find(|line| line.starts_with("views = "));
            views.is_some_and(|views| views.contains(&format!("\"{kind}\"")))
        });
        let keys =
            own.flat_map(|command| command.lines()).filter_map(|line| line.strip_prefix("keys = "));
        let mut keys: Vec<_> =
            keys.map(|keys| keys.trim_matches(['[', ']', '"']).to_owned()).collect();
        // The editor has this key in each view.
        keys.push("q".into());
        keys
    }

    #[test]
    fn the_lists_explain_each_of_their_keys() {
        assert_eq!(keys("endnote"), LIST_KEYS.map(|(key, _)| key));
        assert_eq!(keys("endnote-check"), PROBLEM_KEYS.map(|(key, _)| key));
    }
}
