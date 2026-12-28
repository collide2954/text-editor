//! The listing of a folder with one file on each line, like `dired` in Emacs.

mod drawing;
mod icons;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use jiff::Timestamp;
use text_editor_protocol::{Folder, Item, ItemKind, Standing, Step};

use crate::path;
pub use drawing::date;
pub use icons::{Icon, RowIcon};

/// The style of a piece of a listing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Plain,
    /// The style of the columns beside the names, and of the files that Git ignores.
    Quiet,
    Folder,
    New,
    Changed,
    Danger,
    /// A title, such as the name of a column in a table of a plugin.
    Head,
    /// A value that differs from the one beside it.
    Differs,
    /// A gray bar in place of a text that is still loading.
    Pending,
}

/// A piece of a line in a listing, with one style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub cell: usize,
    pub text: String,
    pub tone: Tone,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Name,
    Date,
    Size,
}

/// A file or a folder in the listing.
#[derive(Clone, Debug)]
pub struct Line {
    pub path: String,
    /// The number of expanded folders that contain the item.
    depth: usize,
    pub item: Item,
    signs: [char; 2],
}

impl Line {
    pub const fn is_folder(&self) -> bool {
        matches!(self.item.kind, ItemKind::Folder | ItemKind::Link { is_folder: true, .. })
    }

    fn is_ignored(&self) -> bool {
        self.signs == IGNORED
    }

    fn indent(&self) -> usize {
        2 * self.depth
    }
}

const NEW: [char; 2] = ['?', '?'];
const IGNORED: [char; 2] = ['!', '!'];

/// The mark of a file for the next file operation.
pub const MARK: char = '*';
/// The flag of a file to delete.
pub const FLAG: char = 'D';

/// A file operation that waits for confirmation.
#[derive(Clone, Debug, Default)]
struct Plan {
    steps: Vec<Step>,
    /// The result of the operation for each path.
    ends: BTreeMap<String, End>,
}

#[derive(Clone, Debug)]
enum End {
    At(String),
    InBin,
}

#[derive(Clone, Debug, Default)]
pub struct Listing {
    path: String,
    /// The items of the listed folder and of each expanded folder, by path.
    folders: BTreeMap<String, Vec<Item>>,
    open: BTreeSet<String>,
    pub branch: Option<String>,
    /// The two status codes of `git status` for each path that is not clean. The paths are relative
    /// to the listed folder, with `/` as the separator.
    standings: BTreeMap<String, [char; 2]>,
    /// The lines after the first one, which shows the path.
    lines: Vec<Line>,
    order: Order,
    hides_ignored: bool,
    is_long: bool,
    now: i64,
    marks: BTreeMap<String, char>,
    /// The marks before each change of them, for undo. The most recent ones are last.
    older_marks: Vec<BTreeMap<String, char>>,
    plan: Option<Plan>,
    /// The names in the buffer while they are editable, one for each line.
    typed: Option<Vec<String>>,
    /// The path that the cursor moves to as soon as the listing contains it.
    pub goal: Option<String>,
    /// Whether an icon is shown before each name.
    pub has_icons: bool,
}

impl Listing {
    pub fn new(folder: Folder) -> Self {
        let mut listing = Self { path: folder.path.clone(), ..Self::default() };
        listing.receive(folder.path, folder.items);
        listing
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// Returns the name of the folder, or the path of a root folder. It is also the name of the
    /// buffer.
    pub fn name(&self) -> &str {
        Some(path::name(&self.path)).filter(|name| !name.is_empty()).unwrap_or(&self.path)
    }

    /// Returns the paths of the listed folder and of all expanded folders.
    pub fn folders(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.path).chain(&self.open)
    }

    /// Stores the items of the listed folder or of an expanded folder.
    pub fn receive(&mut self, folder: String, items: Vec<Item>) {
        self.now = Timestamp::now().as_second();
        self.folders.insert(folder, items);
        self.arrange();
    }

    pub fn receive_standings(&mut self, branch: Option<String>, standings: Vec<Standing>) {
        self.branch = branch;
        let pair = |Standing { path, signs }| (path, signs);
        self.standings = standings.into_iter().map(pair).collect();
        self.arrange();
    }

    /// Expands a folder in place, before the host has sent its items.
    pub fn unfold(&mut self, folder: String) {
        self.open.insert(folder);
        self.arrange();
    }

    /// Collapses a folder, and returns whether it was expanded.
    pub fn fold(&mut self, folder: &str) -> bool {
        self.folders.remove(folder);
        let is_open = self.open.remove(folder);
        self.arrange();
        is_open
    }

    pub fn sort(&mut self) {
        self.order = match self.order {
            Order::Name => Order::Date,
            Order::Date => Order::Size,
            Order::Size => Order::Name,
        };
        self.arrange();
    }

    pub const fn order(&self) -> &'static str {
        match self.order {
            Order::Name => "name",
            Order::Date => "date",
            Order::Size => "size",
        }
    }

    /// Hides or shows the files that Git ignores, and returns whether they are hidden now.
    pub fn hide_ignored(&mut self) -> bool {
        self.hides_ignored ^= true;
        self.arrange();
        self.hides_ignored
    }

    /// Switches between all columns of `ls -l` and the short form.
    pub const fn show_details(&mut self) {
        self.is_long ^= true;
    }

    /// Sets the mark of the files on some lines, or removes it.
    pub fn mark(&mut self, lines: Range<usize>, mark: Option<char>) {
        let lines = lines.filter_map(|line| self.line(line));
        let paths: Vec<_> = lines.map(|line| line.path.clone()).collect();
        self.change_marks(|marks| {
            for path in paths {
                match mark {
                    Some(mark) => marks.insert(path, mark),
                    None => marks.remove(&path),
                };
            }
        });
    }

    pub fn mark_folders(&mut self) {
        let folders = self.lines.iter().filter(|line| line.is_folder());
        let folders: Vec<_> = folders.map(|line| (line.path.clone(), MARK)).collect();
        self.change_marks(|marks| marks.extend(folders));
    }

    /// Inverts the marks. Files that are flagged for deletion do not change.
    pub fn toggle_marks(&mut self) {
        let paths: Vec<_> = self.lines.iter().map(|line| line.path.clone()).collect();
        self.change_marks(|marks| {
            for path in paths {
                match marks.get(&path) {
                    Some(&MARK) => drop(marks.remove(&path)),
                    Some(_) => {}
                    None => drop(marks.insert(path, MARK)),
                }
            }
        });
    }

    pub fn unmark_all(&mut self) {
        self.change_marks(BTreeMap::clear);
    }

    fn change_marks(&mut self, change: impl FnOnce(&mut BTreeMap<String, char>)) {
        let old = self.marks.clone();
        change(&mut self.marks);
        if self.marks != old {
            self.older_marks.push(old);
        }
    }

    /// Undoes the last change of the marks that is still visible, and returns whether there was
    /// one.
    pub fn take_marks_back(&mut self) -> bool {
        while let Some(older) = self.older_marks.pop() {
            let old = std::mem::replace(&mut self.marks, older);
            self.forget_marks_of_others();
            if self.marks != old {
                return true;
            }
        }
        !std::mem::take(&mut self.marks).is_empty()
    }

    /// Removes the marks and their undo history after a file operation.
    pub fn end_marks(&mut self) {
        self.marks.clear();
        self.older_marks.clear();
    }

    /// Removes the marks of files that are not in the listing.
    fn forget_marks_of_others(&mut self) {
        if !self.marks.is_empty() {
            let shown: BTreeSet<_> = self.lines.iter().map(|line| &line.path).collect();
            self.marks.retain(|path, _| shown.contains(path));
        }
    }

    /// Returns the paths with a mark, in the order of the lines.
    pub fn marked(&self, mark: char) -> Vec<String> {
        let lines = self.lines.iter().filter(|line| self.marks.get(&line.path) == Some(&mark));
        lines.map(|line| line.path.clone()).collect()
    }

    /// Shows the result of some steps beside the names, before they run.
    pub fn show_plan(&mut self, steps: Vec<Step>) {
        let end = |step: &Step| {
            let place = |to: &String| {
                let near = path::inside(&self.path, to).filter(|near| !near.is_empty());
                End::At(near.unwrap_or(to).to_owned())
            };
            match step {
                Step::Copy { from, to } | Step::Move { from, to } => {
                    Some((from.clone(), place(to)))
                }
                Step::Delete { path } => Some((path.clone(), End::InBin)),
                Step::MakeFolder { .. } => None,
            }
        };
        let ends = steps.iter().filter_map(end).collect();
        self.plan = Some(Plan { steps, ends });
    }

    /// Removes the plan from the listing, and returns its steps.
    pub fn take_plan(&mut self) -> Option<Vec<Step>> {
        self.plan.take().map(|plan| plan.steps)
    }

    /// Updates the edited names from the text of the buffer. The first call makes them editable.
    pub fn type_names(&mut self, text: &str) {
        self.plan = None;
        self.typed = Some(text.lines().skip(1).map(str::to_owned).collect());
    }

    pub fn stop_names(&mut self) {
        self.plan = None;
        self.typed = None;
    }

    pub const fn is_typed(&self) -> bool {
        self.typed.is_some()
    }

    /// Returns each path with an edited name, and that name.
    pub fn new_names(&self) -> Vec<(String, String)> {
        let typed = self.typed.iter().flatten();
        let pairs = self.lines.iter().zip(typed);
        let new = pairs.filter(|(line, name)| shown(&line.item.name) != **name);
        new.map(|(line, name)| (line.path.clone(), typed_name(name, &line.item.name))).collect()
    }

    /// Returns the item on a line. The first line shows the path of the folder instead.
    pub fn line(&self, line: usize) -> Option<&Line> {
        self.lines.get(line.checked_sub(1)?)
    }

    /// Returns the line of a path.
    pub fn find(&self, path: &str) -> Option<usize> {
        self.lines.iter().position(|line| line.path == path).map(|index| index + 1)
    }

    fn first_line(&self) -> String {
        format!("{}:", shown(&self.path))
    }

    /// Returns the text of the buffer, with the path on the first line and then one name on each
    /// line.
    pub fn text(&self) -> String {
        let mut text = self.first_line();
        for line in &self.lines {
            text.push('\n');
            text.push_str(&shown(&line.item.name));
        }
        text
    }

    /// Returns the names in the current order, for the preview of a folder.
    pub fn summary(&self) -> String {
        let name = |line: &Line| {
            format!("{}{}", shown(&line.item.name), if line.is_folder() { "/" } else { "" })
        };
        self.lines.iter().map(name).collect::<Vec<_>>().join("\n")
    }

    /// Rebuilds the lines after a change of the items, the order or the filter.
    fn arrange(&mut self) {
        let mut lines = Vec::new();
        self.add(&mut lines, &self.path, "", 0);
        self.lines = lines;
        self.forget_marks_of_others();
    }

    /// Adds the lines of a folder and of the expanded folders in it. `place` is the path of the
    /// folder relative to the listed one, with a `/` at its end, or an empty string.
    fn add(&self, lines: &mut Vec<Line>, folder: &str, place: &str, depth: usize) {
        let items = self.folders.get(folder).map_or(&[][..], Vec::as_slice);
        let mut own: Vec<_> = items
            .iter()
            .map(|item| Line {
                path: path::join(folder, &item.name),
                depth,
                signs: self.signs(&format!("{place}{}", item.name)),
                item: item.clone(),
            })
            .filter(|line| !(self.hides_ignored && line.is_ignored()))
            .collect();
        own.sort_by(|one, other| {
            let (first, second) = (&one.item, &other.item);
            let wanted = match self.order {
                Order::Name => Ordering::Equal,
                Order::Date => second.changed.cmp(&first.changed),
                Order::Size if one.is_folder() => Ordering::Equal,
                Order::Size => second.size.cmp(&first.size),
            };
            let folders = other.is_folder().cmp(&one.is_folder());
            folders.then(wanted).then_with(|| by_name(&first.name, &second.name))
        });
        for line in own {
            let (path, place) = (line.path.clone(), format!("{place}{}/", line.item.name));
            lines.push(line);
            if self.open.contains(&path) {
                self.add(lines, &path, &place, depth + 1);
            }
        }
    }

    /// Returns the status codes of `git status` for a file, or a summary of them for a folder. An
    /// item in an untracked or ignored folder has the codes of that folder.
    fn signs(&self, place: &str) -> [char; 2] {
        if self.standings.is_empty() {
            return [' '; 2];
        }
        let own =
            std::iter::once(place).chain(place.rmatch_indices('/').map(|(at, _)| &place[..at]));
        let own = own.chain([""]).find_map(|around| {
            let signs = *self.standings.get(around)?;
            (around == place || signs == NEW || signs == IGNORED).then_some(signs)
        });
        if let Some(signs) = own {
            return signs;
        }
        let start = format!("{place}/");
        let inside = self.standings.range(start.clone()..);
        let inside = inside.take_while(|(path, _)| path.starts_with(&start));
        let mut found = [' '; 2];
        for (_, signs) in inside {
            match *signs {
                NEW if found[1] == ' ' => found[1] = '?',
                NEW | IGNORED => {}
                signs if signs.contains(&'U') => return ['U'; 2],
                [staged, other] => {
                    found[0] = if staged == ' ' { found[0] } else { 'M' };
                    found[1] = if other == ' ' { found[1] } else { 'M' };
                }
            }
        }
        found
    }
}

/// Escapes the line breaks in a name, so that it fits on one line. In such a name, each backslash is
/// also escaped.
pub fn shown(name: &str) -> String {
    if !name.contains('\n') {
        return name.to_owned();
    }
    name.replace('\\', "\\\\").replace('\n', "\\n")
}

/// Returns the edited name of a file. The edited text has escapes only if the old name has them.
fn typed_name(text: &str, old: &str) -> String {
    if !old.contains('\n') {
        return text.to_owned();
    }
    let mut name = String::new();
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match (character, characters.as_str().chars().next()) {
            ('\\', Some(next @ ('n' | '\\'))) => {
                characters.next();
                name.push(if next == 'n' { '\n' } else { next });
            }
            _ => name.push(character),
        }
    }
    name
}

/// Compares two names without regard to case. Numbers in the names are compared by their value.
pub fn by_name(one: &str, other: &str) -> Ordering {
    let (mut first, mut second) = (one, other);
    loop {
        let (Some(left), Some(right)) = (first.chars().next(), second.chars().next()) else {
            return first.len().cmp(&second.len()).then_with(|| one.cmp(other));
        };
        let ordering = if left.is_ascii_digit() && right.is_ascii_digit() {
            let (left, right) = (digits(&mut first), digits(&mut second));
            left.len().cmp(&right.len()).then(left.cmp(right))
        } else {
            first = &first[left.len_utf8()..];
            second = &second[right.len_utf8()..];
            left.to_lowercase().cmp(right.to_lowercase())
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
}

/// Removes the number at the start of a string, and returns it without leading zeros.
fn digits<'a>(text: &mut &'a str) -> &'a str {
    let end = text.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(text.len());
    let (number, rest) = text.split_at(end);
    *text = rest;
    number.trim_start_matches('0')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_have_their_numbers_in_order() {
        let mut names = ["b10", "B9", "a", ".x", "b09", "b9a", "10", "9", "\u{c4}", "b"];
        names.sort_by(|one, other| by_name(one, other));
        assert_eq!(names, [".x", "9", "10", "a", "b", "B9", "b09", "b9a", "b10", "\u{c4}"]);
    }
}
