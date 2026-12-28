//! The file operations of a listing, with their plan, confirmation, execution and undo.

use text_editor_protocol::{Answer, Call, FileId, Problem, Step, Work};

use super::git_view::GitCall;
use super::prompts::Purpose;
use super::{Editor, Effect, Opening, Waiting, explain};
use crate::command::Command;
use crate::key::Key;
use crate::listing::{FLAG, MARK};
use crate::path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Copy,
    Move,
    Delete,
    Rename,
    MakeFolder,
}

/// A file operation that was requested in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    kind: Kind,
    /// The path of the listing.
    listing: String,
    /// The name of a single file, or the number of files.
    what: String,
}

/// A completed file operation.
#[derive(Clone, Debug)]
pub struct Past {
    work: u64,
    task: Task,
    steps: Vec<Step>,
    is_undone: bool,
}

impl Task {
    fn question(&self) -> String {
        let what = &self.what;
        match self.kind {
            Kind::Copy => format!("Copy {what}? (y/n) "),
            Kind::Delete => format!("Move {what} to the recycle bin? (y/n) "),
            _ => format!("Move {what}? (y/n) "),
        }
    }

    fn running(&self) -> String {
        let what = &self.what;
        match self.kind {
            Kind::Copy => format!("Copying {what}"),
            Kind::Move => format!("Moving {what}"),
            Kind::Delete => format!("Moving {what} to the recycle bin"),
            Kind::Rename => format!("Renaming {what}"),
            Kind::MakeFolder => format!("Creating {what}"),
        }
    }

    fn done(&self) -> String {
        let what = &self.what;
        match self.kind {
            Kind::Copy => format!("Copied {what}"),
            Kind::Move => format!("Moved {what}"),
            Kind::Delete => format!("Moved {what} to the recycle bin"),
            Kind::Rename => format!("Renamed {what}"),
            Kind::MakeFolder => format!("Created {what}"),
        }
    }

    fn noun(&self) -> String {
        let what = &self.what;
        match self.kind {
            Kind::Copy => format!("the copy of {what}"),
            Kind::Move => format!("the move of {what}"),
            Kind::Delete => format!("the deletion of {what}"),
            Kind::Rename => format!("the rename of {what}"),
            Kind::MakeFolder => format!("the creation of {what}"),
        }
    }
}

impl Waiting {
    pub(super) const fn is_work(&self) -> bool {
        matches!(self, Self::Work { .. } | Self::TakeBack { .. })
    }

    /// Whether the host changes files for this request. A deleted file can come back after each of them.
    pub(super) const fn changes_files(&self) -> bool {
        let is_in_git = matches!(
            self,
            Self::Git(
                GitCall::Arrange(_)
                    | GitCall::Undo(_)
                    | GitCall::Server(_)
                    | GitCall::Join(_)
                    | GitCall::Local(_)
            )
        );
        is_in_git || self.is_work()
    }
}

/// Returns the file name of a single path, or the number of paths.
fn what(paths: &[String]) -> String {
    match paths {
        [path] => path::name(path).to_owned(),
        _ => format!("{} files", paths.len()),
    }
}

/// Returns the depth, the old path and the new path of each move. The host moves a path before the
/// folders around it, so the deepest path comes first. In an undo, the old and the new path are
/// swapped and the order is reversed.
fn moves(steps: &[Step], is_undo: bool) -> Vec<(usize, &str, &str)> {
    let mut moves: Vec<_> = steps
        .iter()
        .filter_map(|step| match step {
            Step::Move { from, to } if is_undo => Some((to.as_str(), from.as_str())),
            Step::Move { from, to } => Some((from.as_str(), to.as_str())),
            _ => None,
        })
        .map(|(from, to)| (from.matches(['/', '\\']).count(), from, to))
        .collect();
    moves.sort_by_key(|(depth, ..)| std::cmp::Reverse(*depth));
    if is_undo {
        moves.reverse();
    }
    moves
}

/// Returns the path of a file after some moves, or `None` if they changed neither the file nor a
/// folder around it.
fn after(moves: &[(usize, &str, &str)], path: &str) -> Option<String> {
    let mut now = path.to_owned();
    let mut last = None;
    for (depth, from, to) in moves {
        // Two files in a folder may have swapped their names, so only one move applies per depth.
        if last != Some(depth)
            && let Some(new) = path::moved(&now, from, to)
        {
            now = new;
            last = Some(depth);
        }
    }
    (now != path).then_some(now)
}

impl Editor {
    /// Runs a command that changes files in the current listing.
    pub(super) fn work(&mut self, command: Command) -> Vec<Effect> {
        match command {
            Command::DiredMakeFolder => {
                self.ask("Create folder: ".into(), Purpose::MakeFolder);
                return self.ask_for_names();
            }
            Command::DiredFinishNames => return self.finish_names(),
            _ => {}
        }
        let mark = if command == Command::DiredDeleteFlagged { FLAG } else { MARK };
        let mut paths = self.file().listing.as_ref().map_or_default(|all| all.marked(mark));
        if paths.is_empty() && mark == FLAG {
            self.message = "No file is flagged for deletion".into();
            return Vec::new();
        }
        if paths.is_empty() {
            let Some(line) = self.here_in_listing() else { return Vec::new() };
            paths = vec![line.path];
        }
        let what = what(&paths);
        match command {
            Command::DiredCopy => {
                self.ask(format!("Copy {what} to: "), Purpose::Target { kind: Kind::Copy, paths });
            }
            Command::DiredMove => {
                self.ask(format!("Move {what} to: "), Purpose::Target { kind: Kind::Move, paths });
            }
            _ => return self.plan(Kind::Delete, what, Work::Delete { paths }),
        }
        self.ask_for_names()
    }

    /// Requests the plan of a copy or a move to the destination from the prompt.
    pub(super) fn send_files(
        &mut self,
        kind: Kind,
        paths: Vec<String>,
        typed: &str,
    ) -> Vec<Effect> {
        let (what, to) = (what(&paths), path::from_prompt(self.folder(), typed));
        let work = match kind {
            Kind::Copy => Work::Copy { paths, to },
            _ => Work::Move { paths, to },
        };
        self.plan(kind, what, work)
    }

    pub(super) fn make_folder(&mut self, typed: &str) -> Vec<Effect> {
        let path = path::from_prompt(self.folder(), typed);
        self.plan(Kind::MakeFolder, typed.to_owned(), Work::MakeFolder { path })
    }

    /// Requests the plan of a file operation. For a copy, a move or a deletion, the prompt opens
    /// before the response, so that a `y` that was typed before the question does not confirm it.
    fn plan(&mut self, kind: Kind, what: String, work: Work) -> Vec<Effect> {
        if !matches!(kind, Kind::MakeFolder | Kind::Rename) {
            self.ask(String::new(), Purpose::Work { task: None });
        }
        let task = Task { kind, listing: self.file().path().to_owned(), what };
        vec![self.send(Call::Plan { work }, Waiting::Plan(task))]
    }

    pub(super) fn receive_plan(
        &mut self,
        task: Task,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let steps = match result {
            Ok(Answer::Plan(steps)) => Ok(steps),
            Ok(_) => Ok(Vec::new()),
            Err(problem) => Err(explain(&problem)),
        };
        match task.kind {
            Kind::MakeFolder => match steps {
                Ok(steps) => return self.run_steps(task, steps),
                Err(reason) => self.message = reason,
            },
            Kind::Rename => match steps {
                Ok(steps) => self.show_new_names(&task, steps),
                Err(reason) => self.message = reason,
            },
            _ => {
                let waits = Purpose::Work { task: None };
                if self.prompt.as_ref().is_none_or(|prompt| prompt.purpose != waits) {
                    return Vec::new();
                }
                self.prompt = None;
                match steps {
                    Ok(steps) => {
                        self.show_plan(&task, steps);
                        self.ask(task.question(), Purpose::Work { task: Some(task) });
                    }
                    Err(reason) => self.message = reason,
                }
            }
        }
        Vec::new()
    }

    fn show_plan(&mut self, task: &Task, steps: Vec<Step>) {
        let index = self.with_path(&task.listing);
        if let Some(listing) = index.and_then(|index| self.files[index].listing.as_mut()) {
            listing.show_plan(steps);
        }
    }

    /// Removes the plan from the listing and returns its steps.
    pub(super) fn take_plan(&mut self, task: &Task) -> Vec<Step> {
        let index = self.with_path(&task.listing);
        let listing = index.and_then(|index| self.files[index].listing.as_mut());
        listing.and_then(|listing| listing.take_plan()).unwrap_or_default()
    }

    /// Moves the cursor in the listing while its plan waits for confirmation.
    pub(super) fn read_plan(&mut self, key: Key) -> Vec<Effect> {
        let command = self.keys.get([key].as_slice()).copied();
        if let Some(command @ (Command::Up | Command::Down | Command::PageUp | Command::PageDown)) =
            command
        {
            return self.run(command);
        }
        Vec::new()
    }

    /// Runs the confirmed plan.
    pub(super) fn start(&mut self, task: Task) -> Vec<Effect> {
        let steps = self.take_plan(&task);
        self.run_steps(task, steps)
    }

    fn run_steps(&mut self, task: Task, steps: Vec<Step>) -> Vec<Effect> {
        self.message = task.running();
        vec![self.send(Call::Work { steps: steps.clone() }, Waiting::Work { task, steps })]
    }

    pub(super) fn receive_work(
        &mut self,
        task: Task,
        steps: Vec<Step>,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let index = self.with_path(&task.listing);
        let (work, problem) = match result {
            Ok(Answer::Worked { work, problem }) => (work, problem),
            Ok(_) => return Vec::new(),
            Err(problem) => {
                self.message = explain(&problem);
                return index.map_or_default(|index| self.refresh_at(index));
            }
        };
        self.message = match problem {
            Some(problem) => format!("Only partly done. {problem}"),
            None => task.done(),
        };
        if let Some(index) = index {
            let file = &mut self.files[index];
            if task.kind == Kind::Rename {
                file.keep_names();
            }
            if let Some(listing) = &mut file.listing {
                listing.end_marks();
            }
        }
        let new = steps.iter().find_map(|step| match step {
            Step::MakeFolder { path } => Some(path.clone()),
            _ => None,
        });
        let effects = self.after_work(&task.listing, &moves(&steps, false), new);
        self.past.push(Past { work, task, steps, is_undone: false });
        effects
    }

    /// Refreshes the listing after a file operation, and reopens each open file that has moved. The
    /// cursor moves to the path `new`, or else stays on its file.
    fn after_work(
        &mut self,
        listing: &str,
        moves: &[(usize, &str, &str)],
        new: Option<String>,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        if let Some(index) = self.with_path(listing) {
            let file = &mut self.files[index];
            let here = file.line_here().map(|line| line.path.clone());
            let goal = new.or_else(|| after(moves, &here?));
            if let Some(listing) = &mut file.listing {
                let is_near = |goal: &String| {
                    listing.folders().any(|folder| path::folder(goal) == Some(folder))
                };
                listing.goal = goal.filter(is_near);
            }
            effects = self.refresh_visible();
            if !self.files[index].is_visible() {
                effects.extend(self.refresh_at(index));
            }
        }
        let files =
            self.files.iter().filter_map(|file| Some((file.id()?, after(moves, file.path())?)));
        for (file, path) in files.collect::<Vec<_>>() {
            let call = Call::Reopen { file, path };
            effects.push(self.send(call, Waiting::Open(Opening::Moved { file })));
        }
        effects
    }

    /// Changes an open file to its new path, where the host has opened it with a new ID.
    pub(super) fn receive_moved(
        &mut self,
        old: FileId,
        new: FileId,
        path: String,
        text: &str,
    ) -> Vec<Effect> {
        let Some(index) = self.index(old) else {
            return vec![self.send(Call::Close { file: new }, Waiting::Nothing)];
        };
        if let (Some(entry), Some(results)) = (self.files[index].found, self.results_mut()) {
            results.set_path(entry, &path);
        }
        self.move_file(index, new, path, text)
    }

    /// Changes a buffer to a file that the host has opened with the content `text`, sends what the
    /// host lacks, and closes the old file on the host.
    pub(super) fn move_file(
        &mut self,
        index: usize,
        new: FileId,
        path: String,
        text: &str,
    ) -> Vec<Effect> {
        let old = self.files[index].id();
        let change = self.files[index].move_to(new, path, text);
        for (file, _) in
            self.back.iter_mut().chain(&mut self.forward).filter(|(file, _)| Some(*file) == old)
        {
            *file = new;
        }
        let mut effects = Vec::new();
        if !change.is_empty() {
            effects.push(self.send(Call::Edit { file: new, change }, Waiting::Nothing));
        }
        effects.extend(old.map(|old| self.send(Call::Close { file: old }, Waiting::Nothing)));
        effects
    }

    /// Requests the plan for the edited names, or runs it if it is already shown.
    fn finish_names(&mut self) -> Vec<Effect> {
        let path = self.file().path().to_owned();
        let Some(listing) = &mut self.file_mut().listing else { return Vec::new() };
        let names = listing.new_names();
        let paths: Vec<_> = names.iter().map(|(path, _)| path.clone()).collect();
        let what = what(&paths);
        if let Some(steps) = listing.take_plan() {
            let task = Task { kind: Kind::Rename, listing: path, what };
            return self.run_steps(task, steps);
        }
        if names.is_empty() {
            let effects = self.run_in_listing(Command::DiredStopNames);
            self.message = "No name has changed".into();
            return effects;
        }
        self.plan(Kind::Rename, what, Work::Rename { names })
    }

    /// Shows the plan for the edited names, unless they have changed since the request.
    fn show_new_names(&mut self, task: &Task, steps: Vec<Step>) {
        let index = self.with_path(&task.listing);
        let Some(index) = index.filter(|&index| self.files[index].is_typed()) else { return };
        let Some(listing) = &mut self.files[index].listing else { return };
        let planned = steps.iter().filter_map(|step| match step {
            Step::Move { from, to } => Some((from.clone(), path::name(to).to_owned())),
            _ => None,
        });
        if planned.eq(listing.new_names()) {
            listing.show_plan(steps);
            self.message = format!("C-c C-c renames {}, C-c C-k cancels", task.what);
        }
    }

    /// Undoes the last change of the marks, or else the last file operation in this listing. Before
    /// it undoes an older operation or one in another listing, it opens a prompt.
    pub(super) fn undo_in_listing(&mut self) -> Vec<Effect> {
        let Some(listing) = &mut self.file_mut().listing else { return Vec::new() };
        if listing.take_marks_back() {
            return Vec::new();
        }
        let own = self.file().path();
        let is_own = |past: &&Past| past.task.listing == own;
        let last = self.past.iter().rev().find(is_own).map(|past| past.work);
        let left = || self.past.iter().rev().filter(|past| !past.is_undone);
        let Some(past) = left().find(is_own).or_else(|| left().next()) else {
            self.message = "Nothing to undo".into();
            return Vec::new();
        };
        if Some(past.work) == last {
            return self.take_back(past.work);
        }
        let Task { listing, .. } = &past.task;
        let label = format!("Undo {} in {listing}? (y/n) ", past.task.noun());
        self.ask(label, Purpose::TakeBack { work: past.work });
        Vec::new()
    }

    pub(super) fn take_back(&mut self, work: u64) -> Vec<Effect> {
        let Some(past) = self.past.iter_mut().find(|past| past.work == work) else {
            return Vec::new();
        };
        past.is_undone = true;
        self.message = format!("Undoing {}", past.task.noun());
        vec![self.send(Call::TakeBack { work }, Waiting::TakeBack { work })]
    }

    pub(super) fn receive_undo(
        &mut self,
        work: u64,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let Some(past) = self.past.iter_mut().find(|past| past.work == work) else {
            return Vec::new();
        };
        let Past { task, steps, .. } = past.clone();
        if let Err(problem) = result {
            past.is_undone = false;
            self.message = explain(&problem);
            // The host may have undone some of the steps, so the listing is refreshed.
            return self.after_work(&task.listing, &[], None);
        }
        self.message = format!("Undid {}", task.noun());
        let deleted = steps.iter().find_map(|step| match step {
            Step::Delete { path } => Some(path.clone()),
            _ => None,
        });
        self.after_work(&task.listing, &moves(&steps, true), deleted)
    }

    /// Returns the warning for the quit prompt while a file operation is running.
    pub(super) fn running_work(&self) -> Option<String> {
        let runs = self.waiting.values().any(Waiting::is_work);
        runs.then(|| "A file operation is still running".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_follows_all_moves_there_and_back() {
        let step = |from: &str, to: &str| Step::Move { from: from.into(), to: to.into() };
        let steps =
            [step("/a", "/x"), step("/a/b", "/a/c"), step("/a/c", "/a/b"), step("/d", "/e")];
        for (old, new) in [("/a/b/z", "/x/c/z"), ("/a/c", "/x/b"), ("/a/y", "/x/y"), ("/d", "/e")] {
            assert_eq!(after(&moves(&steps, false), old).as_deref(), Some(new));
            assert_eq!(after(&moves(&steps, true), new).as_deref(), Some(old));
        }
        assert_eq!(after(&moves(&steps, false), "/dd"), None);
    }
}
