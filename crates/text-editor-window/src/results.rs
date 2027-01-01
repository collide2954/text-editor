//! The results of a search in the project, as a document whose parts belong to files.
//!
//! The document has the path of each file on a line of its own, and below it the lines with matches. Only
//! those lines can change. An edit there also applies to the file, and an edit in the file to the results.

mod rows;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use text_editor_protocol::FoundFile;
use text_editor_text::{Change, Edit, Lock, Parts, Side, Text, is_in_word, matches};

use self::rows::Rows;
use crate::listing::{Piece, Tone};
use crate::path;
use crate::question::shown;
use crate::screen::{Number, Part, Row, View, cut};

/// A search in the project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Search {
    /// A folder in the project.
    pub folder: String,
    pub input: String,
    pub is_regex: bool,
    /// Whether the search includes the files that Git ignores.
    pub all: bool,
}

/// The document of the results at a point in time.
#[derive(Clone, Debug, Default)]
struct Shown {
    text: Text,
    parts: Parts,
}

impl Shown {
    fn part(&self, part: usize) -> String {
        self.parts.ranges().get(part).map_or_default(|range| self.text.slice(range.clone()))
    }
}

/// A file with matches.
#[derive(Clone, Debug)]
struct Entry {
    path: String,
    /// The index of the first part in the results.
    first: usize,
    /// The parts in the file.
    own: Rows,
    /// The numbers of the first and the last line of each part in the file, counted from 0.
    lines: Vec<[usize; 2]>,
    /// Whether the line of each part continues before and after it.
    is_piece: Vec<[bool; 2]>,
    /// The last known text of the open file.
    text: Text,
    /// The last known undo step of the open file.
    step: usize,
    /// The undo step before the current one, with the parts at that time.
    base: Option<(usize, Rows)>,
    /// The parts at an undo step, before a change that has cut or joined their lines.
    earlier: HashMap<usize, Rows>,
}

/// The changes of the results that a file does not have yet.
#[derive(Clone, Debug)]
pub struct Pending {
    /// The results and the parts in the file before the first of these changes.
    before: Shown,
    own: Rows,
    changes: Vec<Typed>,
    /// Whether the host opens the file for them.
    is_opening: bool,
}

/// Changes of a file that the user has made in the results, from one undo step there to another.
#[derive(Clone, Debug)]
pub struct Typed {
    pub changes: Vec<Change>,
    pub steps: [usize; 2],
    /// Whether an undo or a redo needs lines that the file no longer has. Only the undo of the file itself
    /// can bring them back.
    pub is_blocked: bool,
}

/// An undo step of the results that is also one in some files.
#[derive(Clone, Debug, Default)]
struct Link {
    /// The step before it.
    before: usize,
    /// The files, each with the steps before and after the change.
    files: Vec<(usize, [usize; 2])>,
    /// The files whose lines the step has cut, joined or corrected.
    cut: BTreeSet<usize>,
    /// Whether the step only corrects the text after an undo or a redo, or is the undo of one file alone.
    /// An undo skips it and continues with the step before it.
    is_correction: bool,
}

/// Changes of a file, which then has this text at an undo step.
#[derive(Clone, Debug)]
pub struct Seen {
    pub changes: Vec<Change>,
    pub text: Text,
    pub step: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Results {
    pub search: Search,
    /// The top folder of the project.
    pub root: String,
    /// Whether the project has more matches.
    pub is_cut: bool,
    entries: Vec<Entry>,
    /// The entry of each part.
    owners: Vec<usize>,
    shown: Shown,
    /// The places of the matches in the results.
    matches: Vec<Range<usize>>,
    /// The index of the match at the cursor, while the prompt of the search is open.
    pub current: Option<usize>,
    /// The undo step of the results, and the last one that was new.
    step: usize,
    newest: usize,
    links: HashMap<usize, Link>,
    pending: BTreeMap<usize, Pending>,
    /// Whether the next change comes from a file.
    pub is_following: bool,
    /// The changes of a file since [`Results::take`], or `None` if there is no such file.
    held: Option<Vec<Seen>>,
}

impl Results {
    /// Creates the results of a search in the project with this top folder.
    pub fn new(search: Search, root: &str, files: Vec<FoundFile>, is_cut: bool) -> Self {
        let (mut text, mut end) = (String::new(), 0);
        let mut own = Self { search, root: root.into(), is_cut, ..Self::default() };
        let mut parts = Vec::new();
        let mut add = |line: &str| {
            if !text.is_empty() {
                text.push('\n');
                end += 1;
            }
            text.push_str(line);
            let start = end;
            end += line.chars().count();
            start..end
        };
        for (entry, file) in files.into_iter().enumerate() {
            add(&shown(&file.path));
            let first = parts.len();
            let (mut ranges, mut lines, mut is_piece) = (Vec::new(), Vec::new(), Vec::new());
            for part in file.parts {
                let range = add(&part.text);
                let place =
                    |found: Range<usize>| range.start + found.start..range.start + found.end;
                own.matches.extend(part.matches.into_iter().map(place));
                ranges.push(part.start..part.start + range.len());
                lines.push([part.line, part.line + part.text.matches('\n').count()]);
                is_piece.push(part.is_piece);
                parts.push(range);
                own.owners.push(entry);
            }
            let name = file.path.replace('/', path::separator(root));
            own.entries.push(Entry {
                path: path::join(root, &name),
                first,
                own: Rows::new(ranges),
                lines,
                is_piece,
                text: Text::default(),
                step: 0,
                base: None,
                earlier: HashMap::new(),
            });
        }
        own.shown = Shown { text: Text::from(text.as_str()), parts: Parts::new(parts) };
        own
    }

    pub const fn text(&self) -> &Text {
        &self.shown.text
    }

    /// Returns the lock that allows changes only in the lines that the files have.
    pub fn lock(&self) -> Lock {
        Lock::Outside(Parts::new(self.ranges()))
    }

    /// Returns the place of a part in its file, or `None` if the file no longer has it.
    fn place_in_file(&self, part: usize) -> Option<Range<usize>> {
        let entry = &self.entries[self.owners[part]];
        entry.own.get(part - entry.first)
    }

    /// Returns the places of the lines that the files have.
    pub fn ranges(&self) -> Vec<Range<usize>> {
        let ranges = self.shown.parts.ranges().iter().enumerate();
        let own = ranges.filter(|(part, _)| self.place_in_file(*part).is_some());
        own.map(|(_, range)| range.clone()).collect()
    }

    pub fn matches(&self) -> &[Range<usize>] {
        &self.matches
    }

    /// Adds the line numbers of the files, the paths and the matches to the rows.
    pub fn decorate(&self, view: &View, rows: &mut [Row]) {
        for row in rows.iter_mut() {
            if let Some(number) = self.number_of(row.line - 1) {
                row.number = Number::Other(number);
                let cut = self.cut_ends(&row.range(&self.shown.text));
                row.fringe.is_cut = [0, 1].map(|end| row.fringe.is_cut[end] || cut[end]);
                continue;
            }
            row.number = Number::Hidden;
            let mut parts = std::mem::take(&mut row.parts);
            if row.fringe.is_cut[0] && row.cursors.is_empty() {
                // A path does not scroll to the side with the lines below it.
                let text = self.shown.text.slice(row.range(&self.shown.text));
                parts = Row::plain(&cut(&text, view.cells)).parts;
                row.fringe.is_cut = [false; 2];
            }
            let piece = |part: Part| Piece { cell: part.cell, text: part.text, tone: Tone::Folder };
            row.swatches.clear();
            row.show_pieces(parts.into_iter().map(piece).collect());
        }
        view.mark_found(rows, &self.shown.text, &self.matches, self.current);
    }

    /// Returns the number of files.
    pub const fn files(&self) -> usize {
        self.entries.len()
    }

    /// Returns the index of the file with this path.
    pub fn find(&self, path: &str) -> Option<usize> {
        self.entries.iter().position(|entry| entry.path == path)
    }

    pub fn path(&self, entry: usize) -> &str {
        &self.entries[entry].path
    }

    /// Notes the new path of an open file. The results still show the old one.
    pub fn set_path(&mut self, entry: usize, path: &str) {
        path.clone_into(&mut self.entries[entry].path);
    }

    /// Returns the number of a line in its file, counted from 1, or `None` for the line with a path or one
    /// that the file no longer has.
    pub fn number_of(&self, line: usize) -> Option<usize> {
        let Shown { text, parts } = &self.shown;
        let start = text.line_start(line);
        let part = parts.find(&(start..start))?;
        self.place_in_file(part)?;
        let entry = &self.entries[self.owners[part]];
        let first = text.place(parts.ranges()[part].start).line;
        Some(entry.lines[part - entry.first][0] + line - first + 1)
    }

    /// Whether the line in the file continues before and after the text in this range.
    fn cut_ends(&self, range: &Range<usize>) -> [bool; 2] {
        let Some(part) = self.shown.parts.find(range) else { return [false; 2] };
        let (entry, own) = (&self.entries[self.owners[part]], &self.shown.parts.ranges()[part]);
        let [before, after] = entry.is_piece[part - entry.first];
        [before && range.start == own.start, after && range.end == own.end]
    }

    /// Returns the largest line number of a match in its file.
    pub fn last_number(&self) -> usize {
        let lasts = self.entries.iter().flat_map(|entry| &entry.lines).map(|[_, last]| last + 1);
        lasts.max().unwrap_or(1)
    }

    /// Returns the file at a position of the results, and the position there. The line with a path
    /// belongs to the first part below it. The position is `None` if the file no longer has the line.
    pub fn place_of(&self, position: usize) -> Option<(usize, Option<usize>)> {
        let ranges = self.shown.parts.ranges();
        let part = ranges.partition_point(|part| part.end < position);
        let start = ranges.get(part)?.start;
        let place = self.place_in_file(part);
        Some((self.owners[part], place.map(|own| own.start + position.saturating_sub(start))))
    }

    /// Whether the text of a file has the lines of the results at their places.
    fn fits(&self, entry: usize, own: &Rows, shown: &Shown, text: &Text) -> bool {
        let first = self.entries[entry].first;
        own.iter().all(|(number, range)| {
            range.end <= text.len() && text.slice(range) == shown.part(first + number)
        })
    }

    /// Notes that a file is open with this text at an undo step. Returns `false` if the file has changed
    /// since the search.
    pub fn open(&mut self, entry: usize, text: &Text, step: usize) -> bool {
        let fits = match self.pending.get(&entry) {
            Some(Pending { before, own, .. }) => self.fits(entry, own, before, text),
            None => self.fits(entry, &self.entries[entry].own, &self.shown, text),
        };
        if fits {
            let own = &mut self.entries[entry];
            // The text does not have the pending changes yet.
            let rows = self.pending.get(&entry).map_or(&own.own, |pending| &pending.own);
            for (number, range) in rows.iter() {
                let [start, end] = [range.start, range.end].map(|end| text.place(end).line);
                own.is_piece[number] =
                    [text.line_start(start) < range.start, range.end < text.line_end(end)];
            }
            own.step = step;
            own.base = None;
            own.earlier.clear();
            own.text = text.clone();
            for link in self.links.values_mut() {
                link.files.retain(|(other, _)| *other != entry);
            }
        }
        fits
    }

    /// Follows changes of the results, which now have this text at an undo step. Returns the files whose
    /// lines have changed, for [`Results::take`].
    pub fn follow(&mut self, changes: &[Change], text: &Text, step: usize) -> Vec<usize> {
        let before = self.shown.clone();
        let old = std::mem::replace(&mut self.step, step);
        let is_new = step > self.newest;
        if is_new {
            self.newest = step;
            self.links.insert(step, Link { before: old, ..Link::default() });
        }
        let mut all: BTreeMap<usize, (Rows, Vec<Change>)> = BTreeMap::new();
        let (mut touched, mut blocked) = (BTreeSet::new(), BTreeSet::new());
        for change in changes {
            if !self.is_following {
                let parts = change
                    .edits()
                    .iter()
                    .filter_map(|edit| Some((self.shown.parts.find(&edit.range)?, edit)));
                let mut edits: BTreeMap<usize, Vec<Edit>> = BTreeMap::new();
                for (part, edit) in parts {
                    touched.insert(part);
                    let entry = self.owners[part];
                    let own = &self.entries[entry];
                    let (rows, _) =
                        all.entry(entry).or_insert_with(|| (own.own.clone(), Vec::new()));
                    let Some(place) = rows.get(part - own.first) else {
                        blocked.insert(entry);
                        continue;
                    };
                    let from = self.shown.parts.ranges()[part].start;
                    let place = |position: usize| position - from + place.start;
                    let range = place(edit.range.start)..place(edit.range.end);
                    edits.entry(entry).or_default().push(Edit::new(range, edit.text.as_str()));
                }
                for (entry, edits) in edits {
                    let Some((rows, changes)) = all.get_mut(&entry) else { continue };
                    let Ok(change) = Change::new(edits) else { continue };
                    rows.follow(&change);
                    changes.push(change);
                }
            }
            self.shown.parts.follow(change);
            follow(&mut self.matches, change);
        }
        self.shown.text = text.clone();
        // An undo of an edit that a file has refused does not change anything.
        all.retain(|entry, _| {
            let mut own = touched.iter().filter(|part| self.owners[**part] == *entry);
            own.any(|part| before.part(*part) != self.shown.part(*part))
        });
        if !is_new {
            blocked.extend(self.cut_between(old, step));
        }
        let entries = all.keys().copied().collect();
        for (entry, (rows, changes)) in all {
            let is_blocked = blocked.contains(&entry);
            let own = &mut self.entries[entry].own;
            let old_rows = own.clone();
            if !is_blocked {
                *own = rows;
            }
            let pending = self.pending.entry(entry).or_insert_with(|| Pending {
                before: before.clone(),
                own: old_rows,
                changes: Vec::new(),
                is_opening: false,
            });
            let changes = if is_blocked { Vec::new() } else { changes };
            pending.changes.push(Typed { changes, steps: [old, step], is_blocked });
        }
        entries
    }

    /// Returns the files whose lines a step between two others has cut, joined or corrected. One of the two
    /// is before the other.
    fn cut_between(&self, one: usize, other: usize) -> BTreeSet<usize> {
        let (first, mut step) = (one.min(other), one.max(other));
        let mut files = BTreeSet::new();
        while step > first
            && let Some(link) = self.links.get(&step)
        {
            files.extend(&link.cut);
            step = link.before;
        }
        files
    }

    /// Returns the step that the last corrections belong to.
    fn uncorrected(&self, mut step: usize) -> usize {
        while let Some(link) = self.links.get(&step).filter(|link| link.is_correction) {
            step = link.before;
        }
        step
    }

    /// Returns the undo step for an undo, or `None` at the start.
    pub fn undo_step(&self) -> Option<usize> {
        self.links.get(&self.uncorrected(self.step)).map(|link| link.before)
    }

    /// Returns the undo step for a redo, which is the newest one after the current step.
    pub fn redo_step(&self) -> Option<usize> {
        let next = |step: usize| {
            let links =
                self.links.iter().filter(|(_, own)| own.before == step && !own.is_correction);
            links.map(|(step, _)| *step).max()
        };
        next(self.step).or_else(|| next(self.uncorrected(self.step)))
    }

    /// Notes that the current step is the undo of one file alone.
    pub fn note_undone(&mut self) {
        if let Some(link) = self.links.get_mut(&self.step) {
            link.is_correction = true;
        }
    }

    /// Notes that the results had to return to the lines of a file after the change to this step.
    pub fn note_correction(&mut self, entry: usize, step: usize) {
        if self.step != step
            && let Some(link) = self.links.get_mut(&self.step)
        {
            link.is_correction = true;
            link.cut.insert(entry);
        }
    }

    /// Returns the files with changes that they do not have yet.
    pub fn waiting(&self) -> impl Iterator<Item = usize> {
        self.pending.keys().copied()
    }

    /// Notes that the host opens a file for its changes. Returns `false` if it already does.
    pub fn start_opening(&mut self, entry: usize) -> bool {
        let pending = self.pending.get_mut(&entry);
        pending.is_some_and(|pending| !std::mem::replace(&mut pending.is_opening, true))
    }

    /// Takes the changes for an open file. The editor makes them there, and [`Results::hold`] collects
    /// what the file reports in the meantime.
    pub fn take(&mut self, entry: usize) -> Vec<Typed> {
        self.held = Some(Vec::new());
        self.pending.remove(&entry).map_or_default(|pending| {
            self.entries[entry].own = pending.own;
            pending.changes
        })
    }

    /// Keeps changes that a file reports for [`Results::release`]. Returns `false` if they do not come
    /// from the results.
    pub fn hold(&mut self, seen: &Seen) -> bool {
        self.held.as_mut().map(|held| held.push(seen.clone())).is_some()
    }

    /// Returns the changes of the file since [`Results::take`].
    pub fn release(&mut self) -> Vec<Seen> {
        self.held.take().unwrap_or_default()
    }

    /// Drops the changes for a file, and returns the change that restores its lines in the results.
    pub fn refuse(&mut self, entry: usize) -> Change {
        let Some(pending) = self.pending.remove(&entry) else { return Change::default() };
        self.entries[entry].own = pending.own;
        let parts = self.parts_of(entry);
        let edits = parts.flat_map(|part| {
            let start = self.shown.parts.ranges()[part].start;
            replacements(start, &self.shown.part(part), &pending.before.part(part))
        });
        Change::new(edits.collect()).unwrap_or_default()
    }

    fn parts_of(&self, entry: usize) -> Range<usize> {
        let Entry { first, lines, .. } = &self.entries[entry];
        *first..first + lines.len()
    }

    /// Returns the undo step to which a file has to go for an undo or a redo in the results.
    pub fn step_for(&self, entry: usize, [old, new]: [usize; 2], now: usize) -> Option<usize> {
        let old = self.uncorrected(old);
        let steps = |step: usize, before: usize| {
            let link = self.links.get(&step).filter(|link| link.before == before)?;
            link.files.iter().find(|(other, _)| *other == entry).map(|(_, steps)| *steps)
        };
        let undone = steps(old, new).filter(|[_, after]| *after == now).map(|[before, _]| before);
        undone.or_else(|| {
            steps(new, old).filter(|[before, _]| *before == now).map(|[_, after]| after)
        })
    }

    /// Returns the undo step of a file that continues with the current one of the results.
    pub fn joined(&self, entry: usize, step: usize) -> Option<usize> {
        let link = self.links.get(&step)?;
        link.files.iter().find(|(other, _)| *other == entry).map(|(_, [_, after])| *after)
    }

    /// Notes that an undo step of the results contains the changes of a file between two of its steps.
    /// `has_cut` tells whether these have cut or joined lines.
    pub fn link(&mut self, entry: usize, step: usize, file: [usize; 2], has_cut: bool) {
        let Some(link) = self.links.get_mut(&step) else { return };
        if has_cut {
            link.cut.insert(entry);
        }
        match link.files.iter_mut().find(|(other, _)| *other == entry) {
            Some((_, [_, after])) if *after == file[0] => *after = file[1],
            // The file has other changes in between.
            Some(_) => link.files.retain(|(other, _)| *other != entry),
            None => link.files.push((entry, file)),
        }
    }

    /// Follows changes of an open file. Returns the parts that they have touched, and whether these had to be
    /// cut or joined.
    fn follow_file(&mut self, entry: usize, seen: Seen) -> (BTreeSet<usize>, bool) {
        let Seen { changes, text, step } = seen;
        let own = &mut self.entries[entry];
        let old = std::mem::replace(&mut own.step, step);
        if old != step {
            own.base = Some((old, own.own.clone()));
        }
        let (mut touched, mut has_cut) = (BTreeSet::new(), false);
        for change in &changes {
            let mut next = own.text.clone();
            if change.apply(&mut next).is_err() {
                break;
            }
            let own_touched = own.own.follow_file(change, &own.text, &next, &own.is_piece);
            touched.extend(own_touched.numbers);
            has_cut |= own_touched.has_cut;
            own.text = next;
        }
        if let Some((before, rows)) = own.base.as_ref().filter(|_| has_cut) {
            own.earlier.entry(*before).or_insert_with(|| rows.clone());
        }
        if let Some(rows) = own.earlier.remove(&step) {
            own.own = rows;
            touched = (0..own.lines.len()).collect();
        }
        own.text = text;
        for (number, range) in own.own.iter() {
            own.lines[number] = [range.start, range.end].map(|end| own.text.place(end).line);
        }
        (touched, has_cut)
    }

    /// Follows changes of an open file. Returns the change that brings its lines to the results. `is_whole`
    /// compares all lines, also those that the changes have not touched.
    pub fn gather(&mut self, entry: usize, seen: Vec<Seen>, is_whole: bool) -> Option<Gathered> {
        let old = self.entries[entry].step;
        let (mut touched, mut has_cut) = (BTreeSet::new(), false);
        for seen in seen {
            let own = self.follow_file(entry, seen);
            touched.extend(own.0);
            has_cut |= own.1;
        }
        if is_whole {
            touched = (0..self.entries[entry].lines.len()).collect();
        }
        let step = self.entries[entry].step;
        let change = self.difference(entry, touched);
        if change.is_empty() {
            return None;
        }
        let undone = self.links.get(&self.uncorrected(self.step));
        let is_undone = undone.is_some_and(|link| link.files.contains(&(entry, [step, old])));
        let link = self.links.get(&self.step);
        let link = link.filter(|link| link.files.len() == 1);
        let own = link.and_then(|link| Some((link.before, link.files.first()?)));
        let own = own.filter(|(_, (other, [_, after]))| *other == entry && *after == old);
        let (mut goes_to, mut joins) = (None, None);
        if let Some((before, (_, [first, _]))) = own {
            if *first == step {
                goes_to = Some(before);
            } else if old == step {
                joins = Some(self.step);
            }
        }
        Some(Gathered { change, goes_to, is_undone, joins, steps: [old, step], has_cut })
    }

    /// Returns the change that brings some lines of a file to the results. The line of a part that the file no
    /// longer has is empty.
    fn difference(&self, entry: usize, numbers: impl IntoIterator<Item = usize>) -> Change {
        let own = &self.entries[entry];
        let edits = numbers.into_iter().flat_map(|number| {
            let start = self.shown.parts.ranges()[own.first + number].start;
            let old = self.shown.part(own.first + number);
            let new = own.own.get(number).map_or_default(|range| own.text.slice(range));
            replacements(start, &old, &new)
        });
        Change::new(edits.collect()).unwrap_or_default()
    }

    /// Returns the change that brings all lines of a file to the results.
    pub fn whole_difference(&self, entry: usize) -> Change {
        self.difference(entry, 0..self.entries[entry].lines.len())
    }

    pub const fn step(&self) -> usize {
        self.step
    }
}

/// A change of a file for the results.
#[derive(Clone, Debug)]
pub struct Gathered {
    pub change: Change,
    /// The undo step of the results before the change that the file has undone.
    pub goes_to: Option<usize>,
    /// Whether the file has undone its part of the last step, which also has changes of other files.
    pub is_undone: bool,
    /// The undo step of the results that the change continues.
    pub joins: Option<usize>,
    /// The undo steps of the file before and after the change.
    pub steps: [usize; 2],
    /// Whether the change has cut or joined lines.
    pub has_cut: bool,
}

/// Returns the edits that change a part at this position from `old` to `new`. Each one replaces few
/// words, because a larger edit would remove the marks of the matches in it.
fn replacements(start: usize, old: &str, new: &str) -> Vec<Edit> {
    if old == new {
        return Vec::new();
    }
    let (olds, news): (Vec<_>, Vec<_>) = (old.split('\n').collect(), new.split('\n').collect());
    let (olds, news) = if olds.len() == news.len() { (olds, news) } else { (vec![old], vec![new]) };
    let mut edits = Vec::new();
    let mut at = start;
    for (old, new) in olds.into_iter().zip(news) {
        if old != new {
            edits.extend(replaced_words(at, old, new));
        }
        at += old.chars().count() + 1;
    }
    edits
}

/// Returns the edits between the words that two strings have in common.
fn replaced_words(mut at: usize, old: &str, new: &str) -> Vec<Edit> {
    let (olds, news) = (words(old), words(new));
    let mut edits = Vec::new();
    let (mut i, mut j) = (0, 0);
    let end = (olds.len(), news.len());
    for (next_i, next_j) in matches(&olds, &news).into_iter().chain([end]) {
        let (old, new) = (olds[i..next_i].concat(), news[j..next_j].concat());
        edits.extend(replacement(at, &old, &new));
        let common = olds.get(next_i).map_or(0, |word| word.chars().count());
        at += old.chars().count() + common;
        (i, j) = (next_i + 1, next_j + 1);
    }
    edits
}

/// Splits a string into words and the characters between them.
fn words(text: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let length = rest.find(|own| !is_in_word(own)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(length.max(first.len_utf8()));
        words.push(word);
        rest = after;
    }
    words
}

/// Returns the edit that changes `old` to `new`, without the equal text at both ends.
fn replacement(at: usize, old: &str, new: &str) -> Option<Edit> {
    if old == new {
        return None;
    }
    let start = old.chars().zip(new.chars()).take_while(|(old, new)| old == new).count();
    let (old_count, new_count) = (old.chars().count(), new.chars().count());
    let rest = old_count.min(new_count) - start;
    let end = old.chars().rev().zip(new.chars().rev()).take(rest);
    let end = end.take_while(|(old, new)| old == new).count();
    let text: String = new.chars().skip(start).take(new_count - start - end).collect();
    Some(Edit::new(at + start..at + old_count - end, text))
}

/// Moves the matches with the text of a change.
fn follow(matches: &mut [Range<usize>], change: &Change) {
    let Some(first) = change.edits().first().map(|edit| edit.range.start) else { return };
    let next = matches.partition_point(|found| found.end < first);
    for found in &mut matches[next..] {
        let start = change.map(found.start, Side::After);
        *found = start..change.map(found.end, Side::Before).max(start);
    }
}
