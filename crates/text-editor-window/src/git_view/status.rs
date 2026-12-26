//! The lines of the `*git*` buffer, with the branch and the changed files with their diffs.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use text_editor_protocol::{
    Area, ChangeState, ChangedFile, ChosenPart, Hunk, HunkLineKind, Repository,
};

use super::lines::{Words, of_file, of_hunk_line, pieces, text};
use crate::listing::Tone;
use crate::screen::{Fringe, Row, View};

/// The width of the labels above the sections.
const LABEL: usize = 10;
const AREAS: [Area; 3] = [Area::Untracked, Area::Unstaged, Area::Staged];

/// The content of a line. The numbers are indexes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// A line about the branch, or an empty line.
    Other,
    Section(Area),
    File(usize),
    /// A line above the blocks of a file, such as the one about its mode.
    Note(usize),
    Hunk {
        file: usize,
        hunk: usize,
    },
    Line {
        file: usize,
        hunk: usize,
        line: usize,
    },
}

/// A folded part. The parts of a file start folded, so `Status` keeps the open files instead.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fold {
    Section(Area),
    Hunk(Area, String, String),
}

/// The effect of [`Status::toggle`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggled {
    Done,
    /// The file opens as soon as its diff is there.
    NeedsDiff,
    /// The line has nothing to fold.
    Nothing,
}

/// The place that a line stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A line and a column of a file, counted from 0. The path is relative to the top folder.
    File {
        path: String,
        line: usize,
        column: usize,
    },
    Folder {
        path: String,
    },
    /// The file is not on the disk any more.
    Gone {
        path: String,
    },
}

/// A place in the lines, which [`Status::find`] finds again after a change.
#[derive(Clone, Debug)]
pub struct Mark {
    line: usize,
    area: Option<Area>,
    /// The path of the file, with the block and the line in it.
    file: Option<(String, Option<(usize, usize)>)>,
    /// The files to go to if this one is gone, with the nearest first.
    others: Vec<String>,
}

/// The state of a repository in the `*git*` buffer.
#[derive(Clone, Debug, Default)]
pub struct Status {
    repository: Repository,
    /// The files with a visible diff.
    open: BTreeSet<(Area, String)>,
    folded: BTreeSet<Fold>,
    lines: Vec<(Part, Words)>,
    /// The step with a server that is running, such as `pushing to origin/main`.
    pub running: Option<String>,
}

const fn title(area: Area) -> &'static str {
    match area {
        Area::Untracked => "Untracked files",
        Area::Unstaged => "Unstaged changes",
        Area::Staged => "Staged changes",
    }
}

impl Status {
    pub fn new(repository: Repository) -> Self {
        let mut status = Self { repository, ..Self::default() };
        status.arrange();
        status
    }

    pub const fn repository(&self) -> &Repository {
        &self.repository
    }

    /// Takes a newer state, and returns whether a line can be another one.
    pub fn renew(&mut self, repository: Repository) -> bool {
        if self.repository == repository {
            return false;
        }
        if self.repository.folder != repository.folder {
            (self.open, self.folded) = Default::default();
        }
        self.repository = repository;
        let files = &self.repository.files;
        let has = |area: Area, path: &str| {
            files.iter().any(|file| (file.area, file.path.as_str()) == (area, path))
        };
        self.open.retain(|(area, path)| has(*area, path));
        self.folded.retain(|fold| match fold {
            Fold::Section(_) => true,
            Fold::Hunk(area, path, _) => has(*area, path),
        });
        self.arrange();
        true
    }

    /// Returns the files whose diffs the host has to send.
    pub fn open(&self) -> Vec<(Area, String)> {
        self.open.iter().cloned().collect()
    }

    pub fn text(&self) -> String {
        self.lines.iter().map(|(_, words)| text(words)).collect::<Vec<_>>().join("\n")
    }

    /// Replaces the parts of the rows with colored pieces.
    pub fn fill_rows(&self, rows: &mut [Row], view: &View) {
        for row in rows {
            row.fringe = Fringe::default();
            if let Some((_, words)) = self.lines.get(row.line - 1) {
                row.pieces = pieces(words, &(view.left..view.left + view.cells));
                row.parts.clear();
            }
        }
    }

    fn arrange(&mut self) {
        let mut lines = self.head();
        for area in AREAS {
            let own = self.repository.files.iter().enumerate();
            let own: Vec<_> = own.filter(|(_, file)| file.area == area).collect();
            if own.is_empty() {
                continue;
            }
            let is_folded = self.folded.contains(&Fold::Section(area));
            let end = if is_folded { "\u{2026}" } else { "" };
            let head = format!("{} ({}){end}", title(area), own.len());
            lines.push((Part::Other, Words::new()));
            lines.push((Part::Section(area), vec![(head, Tone::Head)]));
            if !is_folded {
                for (index, file) in own {
                    self.add_file(&mut lines, index, file);
                }
            }
        }
        if self.repository.files.is_empty() {
            lines.push((Part::Other, Words::new()));
            lines.push((Part::Other, vec![("No changes".into(), Tone::Quiet)]));
        }
        self.lines = lines;
    }

    /// Returns the lines about the branch.
    fn head(&self) -> Vec<(Part, Words)> {
        let Repository { branch, last, upstream, merges, .. } = &self.repository;
        let line = |label: &str, name: String, rest: String| {
            let label = (format!("{label:<LABEL$}"), Tone::Quiet);
            (Part::Other, vec![label, (name, Tone::Plain), (rest, Tone::Quiet)])
        };
        let title = last.as_ref().map_or("no commits yet", |last| &last.title);
        let title = text_editor_interface::text::plain_name(title);
        let name = match (branch, last) {
            (Some(branch), _) => branch.clone(),
            (None, last) => format!("detached at {}", last.as_ref().map_or("", |last| &last.id)),
        };
        let mut lines = vec![line("Head:", name, format!("  {title}"))];
        if let Some(upstream) = upstream {
            let distance = match upstream.distance {
                None => "  does not exist any more".into(),
                Some((0, 0)) => String::new(),
                Some((ahead, 0)) => format!("  {ahead} ahead"),
                Some((0, behind)) => format!("  {behind} behind"),
                Some((ahead, behind)) => format!("  {ahead} ahead, {behind} behind"),
            };
            lines.push(line("Upstream:", upstream.name.clone(), distance));
        }
        if let Some(merged) = merges {
            lines.push(line("Merging:", merged.clone(), String::new()));
        }
        lines
    }

    fn add_file(&self, lines: &mut Vec<(Part, Words)>, index: usize, file: &ChangedFile) {
        let mut words = of_file(file);
        if file.area == Area::Untracked {
            // The title of the section says already that they are new.
            words.remove(0);
        }
        lines.push((Part::File(index), words));
        let Some(diff) = file.diff.as_ref().filter(|_| self.is_open(file)) else { return };
        for note in &diff.notes {
            lines.push((Part::Note(index), vec![(note.clone(), Tone::Quiet)]));
        }
        for (hunk, own) in diff.hunks.iter().enumerate() {
            let is_folded = self.folded.contains(&fold_of(file, own));
            let end = if is_folded { "\u{2026}" } else { "" };
            let head = vec![(format!("{}{end}", own.head), Tone::Quiet)];
            lines.push((Part::Hunk { file: index, hunk }, head));
            if !is_folded {
                let own = own.lines.iter().enumerate().map(|(line, own)| {
                    let part = Part::Line { file: index, hunk, line };
                    (part, of_hunk_line(own.kind, &own.text))
                });
                lines.extend(own);
            }
        }
    }

    fn is_open(&self, file: &ChangedFile) -> bool {
        self.open.contains(&(file.area, file.path.clone()))
    }

    fn part(&self, line: usize) -> Part {
        self.lines.get(line).map_or(Part::Other, |(part, _)| *part)
    }

    pub fn file(&self, index: usize) -> Option<&ChangedFile> {
        self.repository.files.get(index)
    }

    /// Returns the change with this area and this path.
    pub fn find_file(&self, area: Area, path: &str) -> Option<&ChangedFile> {
        self.repository.files.iter().find(|file| (file.area, file.path.as_str()) == (area, path))
    }

    fn hunk(&self, file: usize, hunk: usize) -> Option<&Hunk> {
        self.file(file)?.diff.as_ref()?.hunks.get(hunk)
    }

    /// Opens or folds the section, the file or the block of a line, and returns the line that the
    /// cursor then belongs to.
    pub fn toggle(&mut self, line: usize) -> (Toggled, usize) {
        let part = self.part(line);
        let fold = match part {
            Part::Other => return (Toggled::Nothing, line),
            Part::Section(area) => Some(Fold::Section(area)),
            Part::Hunk { file, hunk } | Part::Line { file, hunk, .. } => {
                let file = self.file(file).zip(self.hunk(file, hunk));
                file.map(|(file, hunk)| fold_of(file, hunk))
            }
            Part::File(_) | Part::Note(_) => None,
        };
        let mut toggled = Toggled::Done;
        if let Some(fold) = fold {
            if !self.folded.remove(&fold) {
                self.folded.insert(fold);
            }
        } else if let Part::File(file) | Part::Note(file) = part
            && let Some(file) = self.file(file)
        {
            if file.state == ChangeState::NewFolder {
                return (Toggled::Nothing, line);
            }
            let (key, has_diff) = ((file.area, file.path.clone()), file.diff.is_some());
            if !self.open.remove(&key) {
                self.open.insert(key);
                toggled = if has_diff { Toggled::Done } else { Toggled::NeedsDiff };
            }
        }
        self.arrange();
        let is_head = |own: Part| match part {
            Part::Line { file, hunk, .. } => own == Part::Hunk { file, hunk },
            Part::Note(file) => own == Part::File(file),
            part => own == part,
        };
        let head = self.lines.iter().position(|(own, _)| is_head(*own));
        (toggled, head.unwrap_or(line))
    }

    /// Returns the next line with a file or a block, or the last one before the line.
    pub fn next(&self, line: usize, is_down: bool) -> Option<usize> {
        let is_stop = |line: &usize| matches!(self.part(*line), Part::File(_) | Part::Hunk { .. });
        if is_down {
            (line + 1..self.lines.len()).find(is_stop)
        } else {
            (0..line.min(self.lines.len())).rev().find(is_stop)
        }
    }

    /// Returns the change at a line. A line of a block stands for the whole block.
    pub fn choose_at(&self, line: usize) -> Result<Vec<ChosenPart>, String> {
        let mut choice = Choice::default();
        match self.part(line) {
            Part::Line { file, hunk, .. } => drop(choice.hunks.insert((file, hunk))),
            part => choice.add(part, false),
        }
        self.finish(choice)
    }

    /// Returns the changes in some selected lines. The line of a section, of a file or of a block
    /// stands for all of its changes, unless some of them are selected on their own.
    pub fn choose(
        &self,
        lines: impl IntoIterator<Item = RangeInclusive<usize>>,
    ) -> Result<Vec<ChosenPart>, String> {
        let mut choice = Choice::default();
        for part in lines.into_iter().flatten().map(|line| self.part(line)) {
            let is_change = matches!(part, Part::Line { file, hunk, line }
                if self.hunk(file, hunk).is_some_and(|hunk| hunk.lines[line].kind.is_change()));
            choice.add(part, is_change);
        }
        self.finish(choice)
    }

    fn finish(&self, choice: Choice) -> Result<Vec<ChosenPart>, String> {
        let Choice { sections, files, hunks, lines } = choice;
        let mut chosen: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for (file, hunk) in hunks {
            let own = self.hunk(file, hunk).map_or(0, |hunk| hunk.lines.len());
            if !lines.iter().any(|(other, line)| (*other, line.0) == (file, hunk)) {
                let start = self.start(file, hunk);
                chosen.entry(file).or_default().extend(start..start + own);
            }
        }
        for (file, (hunk, line)) in lines {
            chosen.entry(file).or_default().insert(self.start(file, hunk) + line);
        }
        let mut whole = BTreeSet::new();
        for file in files {
            if chosen.get(&file).is_none_or(|lines| self.has_all(file, lines)) {
                whole.insert(file);
            }
        }
        for area in sections {
            let all = self.repository.files.iter().enumerate();
            let own: Vec<_> =
                all.filter(|(_, file)| file.area == area).map(|(index, _)| index).collect();
            if !own.iter().any(|file| whole.contains(file) || chosen.contains_key(file)) {
                whole.extend(own);
            }
        }
        chosen.retain(|file, _| !whole.contains(file));
        let mut parts = Vec::new();
        for (index, file) in self.repository.files.iter().enumerate() {
            let lines = chosen.get(&index).map(|lines| lines.iter().copied().collect());
            if lines.is_none() && !whole.contains(&index) {
                continue;
            }
            let is_divisible = file.diff.as_ref().is_some_and(|diff| diff.is_divisible);
            if lines.is_some() && !is_divisible {
                let name = text_editor_interface::text::plain_name(&file.path);
                return Err(format!(
                    "{name} changes only as a whole. Go to the line with its name"
                ));
            }
            let (area, path) = (file.area, file.path.clone());
            parts.push(ChosenPart { area, path, id: file.id, lines });
        }
        if parts.is_empty() { Err("No change here".into()) } else { Ok(parts) }
    }

    /// Returns the index of the first line of a block, counted over all blocks of its file.
    fn start(&self, file: usize, hunk: usize) -> usize {
        let hunks = self.file(file).and_then(|file| Some(&file.diff.as_ref()?.hunks));
        hunks.map_or(0, |hunks| hunks[..hunk].iter().map(|hunk| hunk.lines.len()).sum())
    }

    /// Whether these indexes contain each changed line of a file.
    fn has_all(&self, file: usize, lines: &BTreeSet<usize>) -> bool {
        let diff = self.file(file).and_then(|file| file.diff.as_ref());
        let all = diff.iter().flat_map(|diff| &diff.hunks).flat_map(|hunk| &hunk.lines);
        all.enumerate().all(|(index, line)| !line.kind.is_change() || lines.contains(&index))
    }

    /// Returns the number of changed lines in a part, or `None` for a whole file.
    pub fn count(&self, part: &ChosenPart) -> Option<usize> {
        let diff = self.find_file(part.area, &part.path)?.diff.as_ref()?;
        let lines: Vec<_> = diff.hunks.iter().flat_map(|hunk| &hunk.lines).collect();
        let own = part.lines.as_ref()?.iter();
        Some(
            own.filter(|index| lines.get(**index).is_some_and(|line| line.kind.is_change()))
                .count(),
        )
    }

    /// Returns the place that a line stands for. `column` is the column of the cursor.
    pub fn target(&self, line: usize, column: usize) -> Option<Target> {
        let (file, place) = match self.part(line) {
            Part::Other | Part::Section(_) => return None,
            Part::File(file) | Part::Note(file) => (file, None),
            Part::Hunk { file, hunk } => (file, Some((hunk, None))),
            Part::Line { file, hunk, line } => (file, Some((hunk, Some(line)))),
        };
        let file = self.file(file)?;
        let path = file.path.clone();
        match file.state {
            ChangeState::NewFolder | ChangeState::Submodule => {
                return Some(Target::Folder { path });
            }
            ChangeState::Deleted => return Some(Target::Gone { path }),
            _ => {}
        }
        let Some((hunk, line)) = place else {
            return Some(Target::File { path, line: 0, column: 0 });
        };
        let hunk = file.diff.as_ref()?.hunks.get(hunk)?;
        // The line above the block stands for the first change.
        let first = || hunk.lines.iter().position(|line| line.kind.is_change()).unwrap_or(0);
        let index = line.unwrap_or_else(first);
        let is_there = |kind| matches!(kind, HunkLineKind::Kept | HunkLineKind::New);
        let before = hunk.lines[..index].iter().filter(|line| is_there(line.kind)).count();
        // A combined diff has one sign for each side of the merge.
        let signs = if matches!(file.state, ChangeState::Conflict { .. }) { 2 } else { 1 };
        let is_own = line.is_some() && is_there(hunk.lines[index].kind);
        let column = if is_own { column.saturating_sub(signs) } else { 0 };
        Some(Target::File { path, line: hunk.start.saturating_sub(1) + before, column })
    }

    pub fn mark(&self, line: usize) -> Mark {
        let mut mark = Mark { line, area: None, file: None, others: Vec::new() };
        let (file, place) = match self.part(line) {
            Part::Other => return mark,
            Part::Section(area) => return Mark { area: Some(area), ..mark },
            Part::File(file) | Part::Note(file) => (file, None),
            Part::Hunk { file, hunk } => (file, Some((hunk, 0))),
            Part::Line { file, hunk, line } => (file, Some((hunk, line + 1))),
        };
        let files = &self.repository.files;
        let own = &files[file];
        let is_near = |other: &&ChangedFile| other.area == own.area;
        let after = files[file + 1..].iter().filter(is_near);
        let before = files[..file].iter().rev().filter(is_near);
        mark.area = Some(own.area);
        mark.file = Some((own.path.clone(), place));
        mark.others = after.chain(before).map(|file| file.path.clone()).collect();
        mark
    }

    /// Returns the line of a mark. If its block is gone, this is the next block or its file, and
    /// without the file, the file or the section beside it.
    pub fn find(&self, mark: &Mark) -> usize {
        let last = self.lines.len().saturating_sub(1);
        let Some(area) = mark.area else { return mark.line.min(last) };
        let line_of = |part: Part| self.lines.iter().position(|(own, _)| *own == part);
        let index_of = |path: &String| {
            let mut files = self.repository.files.iter();
            files.position(|file| (file.area, &file.path) == (area, path))
        };
        if let Some((path, place)) = &mark.file {
            if let Some(file) = index_of(path) {
                let hunks = self.lines.iter().filter(
                    |(part, _)| matches!(part, Part::Hunk { file: own, .. } if *own == file),
                );
                let count = hunks.count();
                if let Some((hunk, line)) = place.filter(|_| count > 0) {
                    let hunk = hunk.min(count - 1);
                    let own = self.hunk(file, hunk).map_or(0, |hunk| hunk.lines.len());
                    let line = line.min(own).checked_sub(1);
                    let line = line.and_then(|line| line_of(Part::Line { file, hunk, line }));
                    let head = line.or_else(|| line_of(Part::Hunk { file, hunk }));
                    return head.unwrap_or(last);
                }
                if let Some(line) = line_of(Part::File(file)) {
                    return line;
                }
            }
            let other = mark.others.iter().find_map(|path| line_of(Part::File(index_of(path)?)));
            if let Some(line) = other {
                return line;
            }
        }
        let sections = AREAS.iter().filter(|other| **other >= area);
        let mut sections = sections.chain(AREAS.iter().rev().filter(|other| **other < area));
        sections.find_map(|area| line_of(Part::Section(*area))).unwrap_or(0)
    }
}

fn fold_of(file: &ChangedFile, hunk: &Hunk) -> Fold {
    Fold::Hunk(file.area, file.path.clone(), hunk.head.clone())
}

/// The parts in some lines, before the lines of a heading are compared with those below it.
#[derive(Debug, Default)]
struct Choice {
    sections: BTreeSet<Area>,
    files: BTreeSet<usize>,
    hunks: BTreeSet<(usize, usize)>,
    /// The file of each changed line, with the block and the line.
    lines: BTreeSet<(usize, (usize, usize))>,
}

impl Choice {
    fn add(&mut self, part: Part, is_change: bool) {
        match part {
            Part::Section(area) => drop(self.sections.insert(area)),
            Part::File(file) | Part::Note(file) => drop(self.files.insert(file)),
            Part::Hunk { file, hunk } => drop(self.hunks.insert((file, hunk))),
            Part::Line { file, hunk, line } if is_change => {
                self.lines.insert((file, (hunk, line)));
            }
            Part::Other | Part::Line { .. } => {}
        }
    }
}
