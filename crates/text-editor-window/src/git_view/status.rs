//! The lines of the `*git*` buffer, with the branch and the changed files with their diffs.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use text_editor_interface::text::plain_name;
use text_editor_protocol::{
    Area, ChangeState, ChangedFile, ChosenPart, Commit, Hunk, HunkLineKind, Repository, Stash,
    StepKind, Stopped,
};

use super::lines::{Spot, Words, of_commits, of_diff, of_file, of_stashes, pieces, text};
use crate::listing::Tone;
use crate::screen::{Fringe, Row, View};

/// The width of the labels above the sections.
const LABEL: usize = 9;

/// A part of the buffer with a title.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    Files(Area),
    Stashes,
    /// The commits that the upstream does not have.
    Unpushed,
    /// The commits that only the upstream has.
    Unpulled,
}

const SECTIONS: [Section; 6] = [
    Section::Files(Area::Untracked),
    Section::Files(Area::Unstaged),
    Section::Files(Area::Staged),
    Section::Stashes,
    Section::Unpushed,
    Section::Unpulled,
];

/// The content of a line. The numbers are indexes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// A line about the branch, or an empty line.
    Other,
    Section(Section),
    Change(Spot),
    Stash(usize),
    Commit(Section, usize),
}

/// A folded part. The parts of a file start folded, so `Status` keeps the open files instead.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fold {
    Section(Section),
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
    /// A file in which both sides have changed the same lines.
    Conflict {
        path: String,
    },
    Folder {
        path: String,
    },
    /// The file is not on the disk any more.
    Gone {
        path: String,
    },
    Commit {
        /// The hash.
        id: String,
    },
    Stash {
        id: String,
    },
}

/// A place in the lines, which [`Status::find`] finds again after a change.
#[derive(Clone, Debug)]
pub struct Mark {
    line: usize,
    section: Option<Section>,
    /// The hash of the commit, or of the one that keeps the changes in the stash.
    commit: Option<String>,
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

impl Status {
    pub fn new(repository: Repository) -> Self {
        let folded = BTreeSet::from([Fold::Section(Section::Stashes)]);
        let mut status = Self { repository, folded, ..Self::default() };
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
            self.open.clear();
            self.folded = BTreeSet::from([Fold::Section(Section::Stashes)]);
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
            row.fringe = Fringe { is_cut: row.fringe.is_cut, ..Fringe::default() };
            if let Some((_, words)) = self.lines.get(row.line - 1) {
                row.pieces = pieces(words, &(view.left..view.left + view.cells));
                row.parts.clear();
            }
        }
    }

    fn arrange(&mut self) {
        let mut lines = self.head();
        for section in SECTIONS {
            let (title, count) = self.title(section);
            let commits = self.commits(section);
            let is_empty = match section {
                Section::Files(_) | Section::Stashes => count == 0,
                Section::Unpushed | Section::Unpulled => commits.is_empty(),
            };
            if is_empty {
                continue;
            }
            let is_folded = self.folded.contains(&Fold::Section(section));
            let end = if is_folded { "\u{2026}" } else { "" };
            lines.push((Part::Other, Words::new()));
            lines.push((
                Part::Section(section),
                vec![(format!("{title} ({count}){end}"), Tone::Head)],
            ));
            if is_folded {
                continue;
            }
            if let Section::Files(area) = section {
                let own = self.repository.files.iter().enumerate();
                for (index, file) in own.filter(|(_, file)| file.area == area) {
                    self.add_file(&mut lines, index, file);
                }
            }
            if section == Section::Stashes {
                let own = of_stashes(&self.repository.stashes).enumerate();
                lines.extend(own.map(|(index, words)| (Part::Stash(index), words)));
            }
            let own = of_commits(commits).enumerate();
            lines.extend(own.map(|(index, words)| (Part::Commit(section, index), words)));
            let left = count.saturating_sub(commits.len() as u64);
            if left > 0 && !commits.is_empty() {
                let text = format!("{left} more are not listed here");
                lines.push((Part::Other, vec![(text, Tone::Quiet)]));
            }
        }
        if self.repository.files.is_empty() {
            let at = self.head().len();
            let own = vec![("No changes".into(), Tone::Quiet)];
            lines.splice(at..at, [(Part::Other, Words::new()), (Part::Other, own)]);
        }
        self.lines = lines;
    }

    /// Returns the title of a section and the number of its entries.
    fn title(&self, section: Section) -> (String, u64) {
        let Repository { files, upstream, stashes, .. } = &self.repository;
        let name = upstream.as_ref().map_or("", |upstream| &upstream.name);
        let distance = upstream.as_ref().and_then(|upstream| upstream.distance);
        let (ahead, behind) = distance.unwrap_or_default();
        match section {
            Section::Files(area) => {
                let title = match area {
                    Area::Untracked => "Untracked files",
                    Area::Unstaged => "Unstaged changes",
                    Area::Staged => "Staged changes",
                };
                (title.into(), files.iter().filter(|file| file.area == area).count() as u64)
            }
            Section::Stashes => ("Stashes".into(), stashes.len() as u64),
            Section::Unpushed => (format!("Not pushed to {name}"), ahead),
            Section::Unpulled => (format!("Not pulled from {name}"), behind),
        }
    }

    /// Returns the commits in a section.
    fn commits(&self, section: Section) -> &[Commit] {
        match section {
            Section::Files(_) | Section::Stashes => &[],
            Section::Unpushed => &self.repository.unpushed,
            Section::Unpulled => &self.repository.unpulled,
        }
    }

    pub fn is_merging(&self) -> bool {
        self.repository.stopped.as_ref().is_some_and(|own| own.kind == StepKind::Merge)
    }

    /// Returns the lines about the branch.
    fn head(&self) -> Vec<(Part, Words)> {
        let Repository { branch, last, upstream, stopped, .. } = &self.repository;
        let line = |label: &str, name: String, rest: String| {
            let label = (format!("{label:<LABEL$} "), Tone::Quiet);
            (Part::Other, vec![label, (name, Tone::Plain), (rest, Tone::Quiet)])
        };
        let title = last.as_ref().map_or("no commits yet", |last| &last.title);
        let title = plain_name(title);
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
        if let Some(own) = stopped {
            let (label, name, rest) = describe(own);
            lines.push(line(label, name, rest));
            let keys = match own.kind {
                StepKind::Merge => "m m commits the merge, m a aborts it",
                _ => "r r continues, r s skips the commit, r a aborts",
            };
            lines.push(line("", String::new(), keys.into()));
        }
        lines
    }

    fn add_file(&self, lines: &mut Vec<(Part, Words)>, index: usize, file: &ChangedFile) {
        let mut words = of_file(file);
        if file.area == Area::Untracked {
            // The title of the section says already that they are new.
            words.remove(0);
        }
        lines.push((Part::Change(Spot::File(index)), words));
        let Some(diff) = file.diff.as_ref().filter(|_| self.is_open(file)) else { return };
        let is_folded = |_, hunk: &Hunk| self.folded.contains(&fold_of(file, hunk));
        let own = of_diff(index, diff, is_folded);
        lines.extend(own.into_iter().map(|(spot, words)| (Part::Change(spot), words)));
    }

    fn is_open(&self, file: &ChangedFile) -> bool {
        self.open.contains(&(file.area, file.path.clone()))
    }

    fn part(&self, line: usize) -> Part {
        self.lines.get(line).map_or(Part::Other, |(part, _)| *part)
    }

    /// Returns the commit at a line.
    pub fn commit(&self, line: usize) -> Option<&Commit> {
        match self.part(line) {
            Part::Commit(section, index) => self.commits(section).get(index),
            _ => None,
        }
    }

    /// Returns the entry of the stash at a line, with its index.
    pub fn stash(&self, line: usize) -> Option<(usize, &Stash)> {
        match self.part(line) {
            Part::Stash(index) => Some((index, self.repository.stashes.get(index)?)),
            _ => None,
        }
    }

    /// Returns the hash of the commit or of the stash that a line shows.
    fn id(&self, part: Part) -> Option<&String> {
        match part {
            Part::Stash(index) => Some(&self.repository.stashes.get(index)?.id),
            Part::Commit(section, index) => Some(&self.commits(section).get(index)?.id),
            _ => None,
        }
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
            Part::Other | Part::Stash(_) | Part::Commit(..) => return (Toggled::Nothing, line),
            Part::Section(section) => Some(Fold::Section(section)),
            Part::Change(Spot::Hunk { file, hunk } | Spot::Line { file, hunk, .. }) => {
                let file = self.file(file).zip(self.hunk(file, hunk));
                file.map(|(file, hunk)| fold_of(file, hunk))
            }
            Part::Change(Spot::File(_) | Spot::Note(_)) => None,
        };
        let mut toggled = Toggled::Done;
        if let Some(fold) = fold {
            if !self.folded.remove(&fold) {
                self.folded.insert(fold);
            }
        } else if let Part::Change(Spot::File(file) | Spot::Note(file)) = part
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
            Part::Change(Spot::Line { file, hunk, .. }) => {
                own == Part::Change(Spot::Hunk { file, hunk })
            }
            Part::Change(Spot::Note(file)) => own == Part::Change(Spot::File(file)),
            part => own == part,
        };
        let head = self.lines.iter().position(|(own, _)| is_head(*own));
        (toggled, head.unwrap_or(line))
    }

    /// Returns the next line with a file, a block, a stash, a commit or a folded section, or the last one
    /// before the line.
    pub fn next(&self, line: usize, is_down: bool) -> Option<usize> {
        let is_stop = |line: &usize| {
            let part = self.part(*line);
            match part {
                Part::Change(spot) => matches!(spot, Spot::File(_) | Spot::Hunk { .. }),
                Part::Stash(_) | Part::Commit(..) => true,
                Part::Section(section) => self.folded.contains(&Fold::Section(section)),
                Part::Other => false,
            }
        };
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
            Part::Change(Spot::Line { file, hunk, .. }) => drop(choice.hunks.insert((file, hunk))),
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
            let is_change = matches!(part, Part::Change(Spot::Line { file, hunk, line })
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
                let name = plain_name(&file.path);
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
            part @ Part::Commit(..) => {
                return Some(Target::Commit { id: self.id(part)?.clone() });
            }
            part @ Part::Stash(_) => return Some(Target::Stash { id: self.id(part)?.clone() }),
            Part::Change(Spot::File(file) | Spot::Note(file)) => (file, None),
            Part::Change(Spot::Hunk { file, hunk }) => (file, Some((hunk, None))),
            Part::Change(Spot::Line { file, hunk, line }) => (file, Some((hunk, Some(line)))),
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
            let is_conflict = matches!(file.state, ChangeState::Conflict { .. });
            return Some(if is_conflict {
                Target::Conflict { path }
            } else {
                Target::File { path, line: 0, column: 0 }
            });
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
        let mut mark = Mark { line, section: None, commit: None, file: None, others: Vec::new() };
        let (file, place) = match self.part(line) {
            Part::Other => return mark,
            Part::Section(section) => return Mark { section: Some(section), ..mark },
            part @ (Part::Stash(_) | Part::Commit(..)) => {
                let section =
                    if let Part::Commit(section, _) = part { section } else { Section::Stashes };
                let commit = self.id(part).cloned();
                return Mark { section: Some(section), commit, ..mark };
            }
            Part::Change(Spot::File(file) | Spot::Note(file)) => (file, None),
            Part::Change(Spot::Hunk { file, hunk }) => (file, Some((hunk, 0))),
            Part::Change(Spot::Line { file, hunk, line }) => (file, Some((hunk, line + 1))),
        };
        let files = &self.repository.files;
        let own = &files[file];
        let is_near = |other: &&ChangedFile| other.area == own.area;
        let after = files[file + 1..].iter().filter(is_near);
        let before = files[..file].iter().rev().filter(is_near);
        mark.section = Some(Section::Files(own.area));
        mark.file = Some((own.path.clone(), place));
        mark.others = after.chain(before).map(|file| file.path.clone()).collect();
        mark
    }

    /// Returns the line of a mark. If its block is gone, this is the next block or its file, and
    /// without the file, the file or the section beside it. A commit can also be in another section.
    pub fn find(&self, mark: &Mark) -> usize {
        let last = self.lines.len().saturating_sub(1);
        let Some(section) = mark.section else { return mark.line.min(last) };
        let line_of = |part: Part| self.lines.iter().position(|(own, _)| *own == part);
        let index_of = |path: &String| {
            let mut files = self.repository.files.iter();
            files.position(|file| (Section::Files(file.area), &file.path) == (section, path))
        };
        let line_of_commit =
            |id: &String| self.lines.iter().position(|(part, _)| self.id(*part) == Some(id));
        if let Some(line) = mark.commit.as_ref().and_then(line_of_commit) {
            return line;
        }
        if let Some((path, place)) = &mark.file {
            if let Some(file) = index_of(path) {
                let hunks = self.lines.iter().filter(
                    |(part, _)| matches!(part, Part::Change(Spot::Hunk { file: own, .. }) if *own == file),
                );
                let count = hunks.count();
                if let Some((hunk, line)) = place.filter(|_| count > 0) {
                    let hunk = hunk.min(count - 1);
                    let own = self.hunk(file, hunk).map_or(0, |hunk| hunk.lines.len());
                    let line = line.min(own).checked_sub(1);
                    let line = line
                        .and_then(|line| line_of(Part::Change(Spot::Line { file, hunk, line })));
                    let head = line.or_else(|| line_of(Part::Change(Spot::Hunk { file, hunk })));
                    return head.unwrap_or(last);
                }
                if let Some(line) = line_of(Part::Change(Spot::File(file))) {
                    return line;
                }
            }
            let other = mark
                .others
                .iter()
                .find_map(|path| line_of(Part::Change(Spot::File(index_of(path)?))));
            if let Some(line) = other {
                return line;
            }
        }
        let after = SECTIONS.iter().filter(|other| **other >= section);
        let before = SECTIONS.iter().rev().filter(|other| **other < section);
        after.chain(before).find_map(|section| line_of(Part::Section(*section))).unwrap_or(0)
    }
}

/// Returns the label, the name and the rest of the line about a stopped step.
fn describe(own: &Stopped) -> (&'static str, String, String) {
    let number = own.progress.map(|(now, all)| format!("commit {now} of {all}"));
    let commit = own.commit.as_ref().map(|own| format!("{} {}", own.id, plain_name(&own.title)));
    let name = |name: &Option<String>| name.as_deref().map_or_default(plain_name);
    let label = match own.kind {
        StepKind::Merge => return ("Merging:", name(&own.other), String::new()),
        StepKind::Rebase => {
            let base = format!("  onto {}", name(&own.other));
            let parts: Vec<_> = [Some(base), number, commit].into_iter().flatten().collect();
            let branch = own.branch.as_deref().map_or_else(|| "HEAD".into(), plain_name);
            return ("Rebasing:", branch, parts.join(", "));
        }
        StepKind::CherryPick => "Picking:",
        StepKind::Revert => "Reverting:",
        StepKind::Mails => "Applying:",
    };
    (label, commit.or(number).unwrap_or_else(|| "the next commit".into()), String::new())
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
            Part::Section(Section::Files(area)) => drop(self.sections.insert(area)),
            Part::Change(Spot::File(file) | Spot::Note(file)) => drop(self.files.insert(file)),
            Part::Change(Spot::Hunk { file, hunk }) => drop(self.hunks.insert((file, hunk))),
            Part::Change(Spot::Line { file, hunk, line }) if is_change => {
                self.lines.insert((file, (hunk, line)));
            }
            Part::Other
            | Part::Section(_)
            | Part::Stash(_)
            | Part::Commit(..)
            | Part::Change(Spot::Line { .. }) => {}
        }
    }
}
