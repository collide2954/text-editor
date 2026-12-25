//! A folder with its files in lines, as the `dired` of Emacs shows it.

mod drawing;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use jiff::Timestamp;
use text_editor_protocol::{Folder, Item, ItemKind, Standing, Step};

use crate::path;

/// How a part of a listing looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Plain,
    /// What is beside the names, and what Git ignores.
    Quiet,
    Folder,
    New,
    Changed,
    Danger,
}

/// A part of a line in a listing.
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

/// A file or a folder of the listing.
#[derive(Clone, Debug)]
pub struct Line {
    pub path: String,
    /// The number of folders around it that are open in place.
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

/// The mark of a file that work is for, and the one of a file to delete.
pub const MARK: char = '*';
pub const FLAG: char = 'D';

/// Work on files that waits for a yes.
#[derive(Clone, Debug, Default)]
struct Plan {
    steps: Vec<Step>,
    /// What each path becomes.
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
    /// What is in the folder itself and in those that are open in place.
    folders: BTreeMap<String, Vec<Item>>,
    open: BTreeSet<String>,
    pub branch: Option<String>,
    /// What Git says of each path that differs, with `/` between its parts.
    standings: BTreeMap<String, [char; 2]>,
    /// The lines below the one with the path.
    lines: Vec<Line>,
    order: Order,
    hides_ignored: bool,
    is_long: bool,
    now: i64,
    marks: BTreeMap<String, char>,
    /// The marks before each change of them, with the last ones at the end.
    older_marks: Vec<BTreeMap<String, char>>,
    plan: Option<Plan>,
    /// The names in the text while the user changes them, one for each line.
    typed: Option<Vec<String>>,
    /// The cursor goes to this path as soon as it is there.
    pub goal: Option<String>,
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

    /// The name of the folder, which is also the name of the buffer.
    pub fn name(&self) -> &str {
        Some(path::name(&self.path)).filter(|name| !name.is_empty()).unwrap_or(&self.path)
    }

    /// The folder itself and those that are open in place.
    pub fn folders(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.path).chain(&self.open)
    }

    /// Takes what is in the folder itself or in one that is open in place.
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

    /// Opens a folder in place, before the host has said what is in it.
    pub fn unfold(&mut self, folder: String) {
        self.open.insert(folder);
        self.arrange();
    }

    /// Closes a folder that is open in place, if it is.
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

    /// Hides or shows what Git ignores, and says whether it is hidden.
    pub fn hide_ignored(&mut self) -> bool {
        self.hides_ignored ^= true;
        self.arrange();
        self.hides_ignored
    }

    /// Shows the full line of `ls -l`, or the short one.
    pub const fn show_details(&mut self) {
        self.is_long ^= true;
    }

    /// Gives some lines of the text a mark, or takes it away.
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

    /// Marks each line without a mark, and takes the other marks away. A file to delete stays one.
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

    /// Brings the marks before the last change of them back, and says whether there was one.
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

    /// Removes the marks after the work on their files.
    pub fn end_marks(&mut self) {
        self.marks.clear();
        self.older_marks.clear();
    }

    /// Only what the user sees can have a mark.
    fn forget_marks_of_others(&mut self) {
        if !self.marks.is_empty() {
            let shown: BTreeSet<_> = self.lines.iter().map(|line| &line.path).collect();
            self.marks.retain(|path, _| shown.contains(path));
        }
    }

    /// The paths with a mark, in the order of the lines.
    pub fn marked(&self, mark: char) -> Vec<String> {
        let lines = self.lines.iter().filter(|line| self.marks.get(&line.path) == Some(&mark));
        lines.map(|line| line.path.clone()).collect()
    }

    /// Shows what some steps would change.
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

    /// Ends the look at a plan and returns its steps.
    pub fn take_plan(&mut self) -> Option<Vec<Step>> {
        self.plan.take().map(|plan| plan.steps)
    }

    /// Lets the names change in the text.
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

    /// Each path with the new name that the user has written for it.
    pub fn new_names(&self) -> Vec<(String, String)> {
        let typed = self.typed.iter().flatten();
        let pairs = self.lines.iter().zip(typed);
        let new = pairs.filter(|(line, name)| shown(&line.item.name) != **name);
        new.map(|(line, name)| (line.path.clone(), name.clone())).collect()
    }

    /// What a line of the text shows. The first one has the path of the folder.
    pub fn line(&self, line: usize) -> Option<&Line> {
        self.lines.get(line.checked_sub(1)?)
    }

    /// The line of the text with a path.
    pub fn find(&self, path: &str) -> Option<usize> {
        self.lines.iter().position(|line| line.path == path).map(|index| index + 1)
    }

    /// The text with the path and the names, one in each line.
    pub fn text(&self) -> String {
        let mut text = format!("{}:", shown(&self.path));
        for line in &self.lines {
            text.push('\n');
            text.push_str(&shown(&line.item.name));
        }
        text
    }

    /// The names in their order, for a look at the folder.
    pub fn summary(&self) -> String {
        let name = |line: &Line| {
            format!("{}{}", shown(&line.item.name), if line.is_folder() { "/" } else { "" })
        };
        self.lines.iter().map(name).collect::<Vec<_>>().join("\n")
    }

    /// Puts the files into their order again.
    fn arrange(&mut self) {
        let mut lines = Vec::new();
        self.add(&mut lines, &self.path, "", 0);
        self.lines = lines;
        self.forget_marks_of_others();
    }

    /// Adds what is in a folder. The place of the folder is the path from the listed one.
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

    /// The letters of Git for a file, or for all that is in a folder.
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

/// A name in one line.
pub fn shown(name: &str) -> String {
    name.replace('\n', "\\n")
}

/// Compares two names without their capitals, and the numbers in them by their value.
fn by_name(one: &str, other: &str) -> Ordering {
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

/// Takes the number at the start of a text, without the zeros before it.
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
