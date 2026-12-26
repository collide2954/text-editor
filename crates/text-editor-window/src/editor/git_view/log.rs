//! The `*git log*` buffer with the commits of a branch, and the pane with one commit.

use jiff::tz::TimeZone;
use text_editor_protocol::{Answer, Call, Commit, GitStep, Log, Problem, WholeCommit};
use text_editor_text::{Selection, Selections, Text};

use super::branches::BranchDeal;
use super::{GitCall, locked};
use crate::command::Command;
use crate::editor::reading::Cover;
use crate::editor::{Editor, Effect, Waiting, explain};
use crate::file::File;
use crate::git_view::{Commits, DiffPane, GitBuffer, Status};

/// The number of commits in a new log, as in Magit.
const COUNT: usize = 256;

pub(super) const ONLY_IN_LOG: &str = "This command works only in the *git log* buffer";

impl File {
    pub(in crate::editor) fn commits(&self) -> Option<&Commits> {
        self.git.as_deref()?.commits()
    }

    /// Takes a newer log. The cursor stays at its commit.
    fn renew_log(&mut self, log: Log) {
        let old = self.document.text().place(self.cursor());
        let Some(GitBuffer::Log(commits)) = self.git.as_deref_mut() else { return };
        let id = commits.commit(old.line).map(|commit| commit.id.clone());
        **commits = Commits::new(log);
        let line = id.and_then(|id| commits.find(&id));
        let text = Text::from(commits.text().as_str());
        let line = line.unwrap_or(old.line).min(text.line_count() - 1);
        self.write_lines(text, old, line);
    }
}

impl Editor {
    /// Whether the keyboard focus is in the pane with a commit.
    pub(in crate::editor) fn in_commit(&self) -> bool {
        self.in_pane && self.cover == Some(Cover::Commit)
    }

    pub(in crate::editor) fn in_log(&self) -> bool {
        !self.in_pane && self.file().commits().is_some()
    }

    fn log_index(&self) -> Option<usize> {
        self.files.iter().position(|file| file.commits().is_some())
    }

    /// Runs a command of the Git view in the pane with a commit.
    pub(super) fn run_in_commit(&mut self, command: Command) {
        let Some(pane) = self.covers.commit.as_mut() else { return };
        let message = match command {
            Command::GitUnfold if !pane.toggle() => "Nothing to unfold here",
            Command::GitNext if !pane.step(true) => "No more changes",
            Command::GitPrevious if !pane.step(false) => "No changes above",
            Command::GitUnfold | Command::GitNext | Command::GitPrevious => return,
            _ => super::ONLY_HERE,
        };
        self.message = message.into();
    }

    /// Runs a command of the Git view in the `*git log*` buffer.
    pub(super) fn run_in_log(&mut self, command: Command) -> Vec<Effect> {
        let line = self.document().text().place(self.file().cursor()).line;
        let Some(commits) = self.file().commits() else { return Vec::new() };
        match command {
            Command::GitLog | Command::GitRefresh => {
                let (folder, count) = (commits.log().folder.clone(), self.git_view.count);
                return self.ask_for_log(folder, count, true);
            }
            Command::GitLogMore if commits.log().has_more => {
                let (folder, count) = (commits.log().folder.clone(), self.git_view.count * 2);
                return self.ask_for_log(folder, count, true);
            }
            Command::GitLogMore => self.message = "There are no older commits".into(),
            Command::GitVisit => {
                if let Some(commit) = commits.commit(line) {
                    let step = GitStep::Show { id: commit.id.clone() };
                    return self.ask_for_commit(commits.log().folder.clone(), step, true);
                }
                self.message = "No commit here".into();
            }
            Command::GitCreate | Command::GitCreateOnly => {
                let switches = command == Command::GitCreate;
                return self.ask_for_branch(BranchDeal::Create { switches });
            }
            Command::GitNext | Command::GitPrevious => {
                let is_down = command == Command::GitNext;
                if let Some(line) = commits.next(line, is_down) {
                    self.glide_to(line);
                    return self.follow_commit();
                }
                self.message = if is_down { "No more commits" } else { "No commits above" }.into();
            }
            _ => self.message = super::ONLY_HERE.into(),
        }
        Vec::new()
    }

    /// Requests the commits of the current branch in the repository of `*git*`.
    pub(super) fn open_log(&mut self) -> Vec<Effect> {
        let folder = self.status().map(|status| status.repository().folder.clone());
        folder.map_or_default(|folder| self.ask_for_log(folder, COUNT, true))
    }

    fn ask_for_log(&mut self, folder: String, count: usize, shows: bool) -> Vec<Effect> {
        self.git_view.newest_log = self.next_call;
        let call = Call::Git { folder, step: GitStep::Log { count } };
        vec![self.send(call, Waiting::Git(GitCall::Log { count, shows }))]
    }

    /// Reads the commits in an open log again, after another state of the branch.
    pub(super) fn renew_log(&mut self) -> Vec<Effect> {
        let Some(index) = self.log_index() else { return Vec::new() };
        let folder = self.files[index].commits().map(|own| own.log().folder.clone());
        let is_same = folder.as_ref() == self.status().map(|own| &own.repository().folder);
        let folder = folder.filter(|_| is_same);
        folder.map_or_default(|folder| self.ask_for_log(folder, self.git_view.count, false))
    }

    pub(super) fn receive_log(
        &mut self,
        id: u64,
        (count, shows): (usize, bool),
        result: Result<Answer, Problem>,
    ) {
        let log = match result {
            _ if id != self.git_view.newest_log => return,
            Ok(Answer::Log(log)) => *log,
            Ok(_) => return,
            Err(problem) => {
                self.message = explain(&problem);
                return;
            }
        };
        let index = self.log_index();
        let marks_lines = self.is_searching() || self.asks_for_letters();
        if self.prompt.is_some() && shows || index == Some(self.current) && marks_lines {
            return;
        }
        if log.commits.is_empty() && index.is_none() {
            let branch = log.branch.unwrap_or_default();
            self.message = format!("{branch} does not have a commit yet");
            return;
        }
        self.git_view.count = count;
        if let Some(index) = index {
            self.files[index].renew_log(log);
        } else if shows {
            let commits = Commits::new(log);
            let text = Text::from(commits.text().as_str());
            self.files.push(File::of_git(GitBuffer::Log(Box::new(commits)), locked(text)));
            // The cursor starts at the last commit.
            let file = self.files.last_mut();
            let first = |file: &mut File| {
                let head = file.document.text().line_start(1);
                file.document.select(&Selections::new(vec![Selection::cursor(head)]));
            };
            file.map(first);
        }
        if let Some(index) = self.log_index().filter(|_| shows) {
            self.in_pane = false;
            self.show(index);
        }
    }

    /// Requests a commit or changes in the stash for the pane.
    pub(super) fn ask_for_commit(
        &mut self,
        folder: String,
        step: GitStep,
        has_focus: bool,
    ) -> Vec<Effect> {
        self.git_view.newest_commit = self.next_call;
        let call = Call::Git { folder, step };
        vec![self.send(call, Waiting::Git(GitCall::Show { has_focus }))]
    }

    /// Shows the commit at the cursor in the pane, if the pane is open with another one.
    pub(super) fn follow_commit(&mut self) -> Vec<Effect> {
        if self.cover != Some(Cover::Commit) {
            return Vec::new();
        }
        let commit = self.commit_here().map(|commit| GitStep::Show { id: commit.id.clone() });
        let step = commit.or_else(|| {
            let (_, own) = self.stash_here()?;
            Some(GitStep::ShowStash { id: own.id.clone() })
        });
        let folder = self.file().git.as_ref().map(|git| git.folder().to_owned());
        let own = folder.zip(step);
        own.map_or_default(|(folder, step)| self.ask_for_commit(folder, step, false))
    }

    /// Returns the commit at the cursor in `*git log*` or `*git*`.
    pub(super) fn commit_here(&self) -> Option<&Commit> {
        let line = self.document().text().place(self.file().cursor()).line;
        let file = self.file();
        let in_log = file.commits().and_then(|commits| commits.commit(line));
        in_log.or_else(|| file.git_status()?.commit(line))
    }

    pub(super) fn receive_whole_commit(
        &mut self,
        id: u64,
        has_focus: bool,
        result: Result<Answer, Problem>,
    ) {
        if id != self.git_view.newest_commit {
            return;
        }
        match result {
            Ok(Answer::Commit(commit)) => self.show_commit(*commit, has_focus),
            Ok(_) => {}
            Err(Problem::Outdated) => {
                self.message = "This commit does not exist any more. g reads the list again".into();
            }
            Err(problem) => self.message = explain(&problem),
        }
    }

    fn show_commit(&mut self, commit: WholeCommit, has_focus: bool) {
        let is_open = self.cover == Some(Cover::Commit);
        // The user can have another buffer or a prompt by now.
        let is_wanted = self.file().git.as_ref().is_some_and(|git| git.message().is_none())
            && self.prompt.is_none()
            && (!self.in_pane || is_open);
        if !is_wanted || !has_focus && !is_open {
            return;
        }
        self.covers.commit = Some(Box::new(DiffPane::of_commit(commit, &TimeZone::system())));
        if has_focus {
            self.read_in(Cover::Commit);
        } else {
            self.fit_cover();
        }
    }
}

/// Whether two states of a repository can have different logs.
pub(super) fn has_moved(old: &Status, new: &Status) -> bool {
    let (old, new) = (old.repository(), new.repository());
    (&old.branch, &old.last, &old.upstream) != (&new.branch, &new.last, &new.upstream)
}
