//! Work on files from a listing: the plan, the question, the work itself and its undo.

use text_editor_protocol::{Answer, Call, FileId, Problem, Step, Work};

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

/// Work that the user wants in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    kind: Kind,
    /// The path of the listing.
    listing: String,
    /// The name of the only file, or the number of files.
    what: String,
}

/// Work that is done.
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
            Kind::MakeFolder => format!("Making {what}"),
        }
    }

    fn done(&self) -> String {
        let what = &self.what;
        match self.kind {
            Kind::Copy => format!("Copied {what}"),
            Kind::Move => format!("Moved {what}"),
            Kind::Delete => format!("Moved {what} to the recycle bin"),
            Kind::Rename => format!("Renamed {what}"),
            Kind::MakeFolder => format!("Made {what}"),
        }
    }

    fn noun(&self) -> String {
        let what = &self.what;
        match self.kind {
            Kind::Copy => format!("the copy of {what}"),
            Kind::Move => format!("the move of {what}"),
            Kind::Delete => format!("the deletion of {what}"),
            Kind::Rename => format!("the new name of {what}"),
            Kind::MakeFolder => format!("the new folder {what}"),
        }
    }
}

impl Waiting {
    pub(super) const fn is_work(&self) -> bool {
        matches!(self, Self::Work { .. } | Self::TakeBack { .. })
    }
}

/// The name of the only path, or the number of them.
fn what(paths: &[String]) -> String {
    match paths {
        [path] => path::name(path).to_owned(),
        _ => format!("{} files", paths.len()),
    }
}

/// Where each moved path went, or came from in an undo, with the number of folders around it. What
/// is deeper got its new name before the folders around it, so it comes first here, too.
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

/// Where a path is after some moves, if one of them was for it or for a folder around it.
fn after(moves: &[(usize, &str, &str)], path: &str) -> Option<String> {
    let mut now = path.to_owned();
    let mut last = None;
    for (depth, from, to) in moves {
        // Two files of one folder can have changed places.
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
    /// Runs a command that works on the files of the shown listing.
    pub(super) fn work(&mut self, command: Command) -> Vec<Effect> {
        match command {
            Command::DiredMakeFolder => {
                self.ask("Make folder: ".into(), Purpose::MakeFolder);
                return Vec::new();
            }
            Command::DiredFinishNames => return self.finish_names(),
            _ => {}
        }
        let mark = if command == Command::DiredDeleteFlagged { FLAG } else { MARK };
        let mut paths = self.file().listing.as_ref().map_or_default(|all| all.marked(mark));
        if paths.is_empty() && mark == FLAG {
            self.message = "No file has the mark D".into();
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
        Vec::new()
    }

    /// Goes on with a copy or a move after the user has written where to.
    pub(super) fn send_files(
        &mut self,
        kind: Kind,
        paths: Vec<String>,
        typed: &str,
    ) -> Vec<Effect> {
        let (what, to) = (what(&paths), path::meant(self.folder(), typed));
        let work = match kind {
            Kind::Copy => Work::Copy { paths, to },
            _ => Work::Move { paths, to },
        };
        self.plan(kind, what, work)
    }

    pub(super) fn make_folder(&mut self, typed: &str) -> Vec<Effect> {
        let path = path::meant(self.folder(), typed);
        self.plan(Kind::MakeFolder, typed.to_owned(), Work::MakeFolder { path })
    }

    /// Asks the host what a work would do. The prompt takes the keys at once, so that no letter
    /// before the question is an answer to it.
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
                self.show_late();
                self.ask_next();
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

    /// Ends the look at a plan and returns its steps.
    pub(super) fn take_plan(&mut self, task: &Task) -> Vec<Step> {
        let index = self.with_path(&task.listing);
        let listing = index.and_then(|index| self.files[index].listing.as_mut());
        listing.and_then(|listing| listing.take_plan()).unwrap_or_default()
    }

    /// Moves through the listing while its plan waits for an answer.
    pub(super) fn read_plan(&mut self, key: Key) {
        let command = self.keys.get([key].as_slice()).copied();
        if let Some(command @ (Command::Up | Command::Down | Command::PageUp | Command::PageDown)) =
            command
        {
            self.run(command);
        }
    }

    /// Does the work with the plan that the user has seen.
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
            Some(problem) => format!("Only a part is done. {problem}"),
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

    /// Shows the new state of the disk after some moves. The cursor goes to a new path, or else it
    /// stays with its file.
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
            effects = self.refresh_at(index);
            if index != self.current {
                effects.extend(self.refresh());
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

    /// Goes on with a file at its new place. The host has opened it there as another file.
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
        let change = self.files[index].move_to(new, path, text);
        for (file, _) in self.back.iter_mut().filter(|(file, _)| *file == old) {
            *file = new;
        }
        let mut effects = Vec::new();
        if !change.is_empty() {
            effects.push(self.send(Call::Edit { file: new, change }, Waiting::Nothing));
        }
        effects.push(self.send(Call::Close { file: old }, Waiting::Nothing));
        effects
    }

    /// Shows the new names, or gives them when the user has seen them.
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

    /// Shows the plan for the new names, if they are still the same.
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
            self.message = format!("C-c C-c renames {}, C-c C-k stops", task.what);
        }
    }

    /// Takes back the last change of the marks, or else the last work in this listing. It asks
    /// before it goes to older work or to work in another listing.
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
            self.message = "There is nothing to undo in this listing".into();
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
            // A part can be back, and the files tell.
            return self.after_work(&task.listing, &[], None);
        }
        self.message = format!("Undone: {}", task.noun());
        let deleted = steps.iter().find_map(|step| match step {
            Step::Delete { path } => Some(path.clone()),
            _ => None,
        });
        self.after_work(&task.listing, &moves(&steps, true), deleted)
    }

    /// What is asked before the editor ends while files are on their way.
    pub(super) fn running_work(&self) -> Option<String> {
        let runs = self.waiting.values().any(Waiting::is_work);
        runs.then(|| "Work on files still runs".into())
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
