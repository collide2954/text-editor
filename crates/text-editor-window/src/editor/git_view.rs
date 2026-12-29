//! The `*git*` buffer, which shows the changes of a repository. Its keys stage and discard them.

mod branches;
mod commit;
mod log;
mod server;
mod stash;
mod step;
mod stopped;
mod undo;

use std::collections::HashMap;
use std::ops::RangeInclusive;

use text_editor_interface::text::plain_name;
use text_editor_protocol::{
    Answer, Area, Call, ChangeState, ChangedFile, ChosenPart, CommitContent, Draft, FileId,
    GitStep, Problem, Repository, StageAct, StopAct, Stopped,
};
use text_editor_text::{Document, Lock, Place, Selection, Selections, Text};

use branches::BranchDeal;
pub use branches::{Branching, Listed};
pub use server::{Choosing, Deal};
use server::{Joining, Running, ServerStep};
use stash::StashDeal;
pub use stash::Stashing;
use step::LocalStep;
use undo::Undo;

use super::conflicts::Solving;
use super::dired::Reading;
use super::options::Pick;
use super::prompts::Purpose;
use super::questions::Blocked;
use super::{Editor, Effect, Opening, Waiting, bindings, explain};
use crate::colors::Colors;
use crate::command::{Command, GIT_COMMIT_KEYS, GIT_LOG_KEYS, GIT_MESSAGE_KEYS, GIT_STATUS_KEYS};
use crate::file::File;
use crate::git_view::{GitBuffer, Status, Target, Toggled, shown_name};
use crate::key::Key;
use crate::path;
use crate::question::list;

const ONLY_HERE: &str = "This command works only in the *git* buffer";

/// The state of the Git view besides its buffers.
#[derive(Debug)]
pub struct GitView {
    pub status_keys: HashMap<Vec<Key>, Command>,
    pub message_keys: HashMap<Vec<Key>, Command>,
    pub log_keys: HashMap<Vec<Key>, Command>,
    /// The keys in the pane with a commit.
    pub commit_keys: HashMap<Vec<Key>, Command>,
    /// The ID of the last request for the state of the repository. Older answers do not count.
    newest: u64,
    /// The same for the log and for the commit in the pane.
    newest_log: u64,
    newest_commit: u64,
    /// The maximum number of commits in the log.
    count: usize,
    /// Whether the buffer appears with the next answer.
    shows: bool,
    /// Whether the buffer appears as soon as the prompt closes.
    is_late: bool,
    /// Whether the state has to be read again after a search or a jump to a label in the buffer.
    is_old: bool,
    /// The text of the last message without a commit, and whether it was for a change of the last
    /// commit.
    canceled: Option<(bool, String)>,
    /// The last act, if `C-/` can undo it.
    undo: Option<Undo>,
    /// The files that are being saved, and the step after that.
    after_saves: Option<(Vec<FileId>, LocalStep)>,
    /// The step with a server that is running.
    running: Option<Running>,
    /// The output of Git and the server in the last one.
    output: Option<String>,
}

impl Default for GitView {
    fn default() -> Self {
        Self {
            status_keys: bindings(GIT_STATUS_KEYS),
            message_keys: bindings(GIT_MESSAGE_KEYS),
            log_keys: bindings(GIT_LOG_KEYS),
            commit_keys: bindings(GIT_COMMIT_KEYS),
            newest: 0,
            newest_log: 0,
            newest_commit: 0,
            count: 0,
            shows: false,
            is_late: false,
            is_old: false,
            canceled: None,
            undo: None,
            after_saves: None,
            running: None,
            output: None,
        }
    }
}

/// An act on some changes of a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrangement {
    folder: String,
    act: StageAct,
    parts: Vec<ChosenPart>,
    /// The description for the message after the act.
    about: String,
}

/// A pending call of the Git view.
#[derive(Clone, Debug)]
pub enum GitCall {
    State,
    Arrange(Arrangement),
    /// `is_again` is set if the message is open already, and only its changes are read again.
    Draft {
        content: CommitContent,
        is_again: bool,
    },
    Commit,
    LastDiscard {
        folder: String,
    },
    Undo(Undo),
    Remotes {
        deal: Deal,
        folder: String,
    },
    Server(ServerStep),
    Join(Joining),
    Branches {
        deal: BranchDeal,
        folder: String,
        /// The commit at the cursor.
        here: Option<Listed>,
    },
    Local(LocalStep),
    Log {
        count: usize,
        shows: bool,
    },
    /// `has_focus` is set if the keyboard focus goes to the pane.
    Show {
        has_focus: bool,
    },
}

/// An action of the Git view that waits for the trust of the user.
#[derive(Clone, Debug)]
pub enum GitAct {
    Arrange(Arrangement),
    Commit,
    Undo(Undo),
    Server(ServerStep),
    Join(Joining),
    Local(LocalStep),
}

/// A question of the Git view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitQuestion {
    /// Before a discard, and before a file with the marks of a conflict is staged.
    Arrange(Arrangement),
    /// Without a staged change, a commit can take all changes in tracked files.
    CommitAll,
    /// The last commit is already on a server.
    AmendPushed(Box<Draft>),
    /// Brings a discard back that was not the last act.
    Undo(Undo),
    /// A step with a server, after the choice of an option or before a push with force.
    Server(ServerStep),
    /// Opens the prompt for a branch or a remote that is not an option.
    Elsewhere(Choosing),
    /// Asks before a push with force.
    Force(Choosing),
    /// The same after the choice of the branch, with the text of the question.
    ForceTo { label: String, own: ServerStep },
    /// Combines the current branch with another one.
    Join(Joining),
    /// A step after a question about its consequences.
    Local(LocalStep),
    /// Opens the prompt for the message of new changes in the stash.
    Stash(Stashing),
    /// Keeps one version of a conflict in a file, or goes to another conflict.
    Conflict(Solving),
    /// The same after the files with unsaved text are saved.
    SaveFirst(LocalStep),
}

impl File {
    pub(super) fn of_git(buffer: GitBuffer, document: Document) -> Self {
        let mut file = Self::default();
        // The rows of a message follow the changes from this text.
        let colors = Colors::new(document.text().clone());
        (file.git, file.colors, file.document) = (Some(Box::new(buffer)), colors, document);
        file
    }

    fn status_mut(&mut self) -> Option<&mut Status> {
        match self.git.as_deref_mut()? {
            GitBuffer::Status(status) => Some(status),
            GitBuffer::Log(_) | GitBuffer::Message(_) => None,
        }
    }

    /// Writes the lines of the status into the document. `write_lines` describes the cursor.
    fn write_status(&mut self, old: Place, line: usize) {
        let Some(status) = self.git.as_deref().and_then(GitBuffer::status) else { return };
        let text = Text::from(status.text().as_str());
        self.write_lines(text, old, line);
    }

    /// Replaces the text of a list. The cursor goes to a line, which keeps the row that the line `old`
    /// had.
    fn write_lines(&mut self, text: Text, old: Place, line: usize) {
        let column = if line == old.line { old.column } else { 0 };
        let head = text.position(Place { line, column });
        let fits = text.line_count() <= self.view.rows;
        self.document = locked(text);
        self.document.select(&Selections::new(vec![Selection::cursor(head)]));
        let text = self.document.text();
        let rows = if fits {
            -self.view.top.cast_signed()
        } else {
            line.cast_signed() - old.line.cast_signed()
        };
        self.view.scroll(rows, text);
        self.follows = true;
    }
}

fn locked(text: Text) -> Document {
    let mut document = Document::new(text);
    document.set_lock(Lock::All);
    document
}

impl Editor {
    pub(super) fn in_git_status(&self) -> bool {
        !self.in_pane && self.file().git_status().is_some()
    }

    /// Whether the keyboard focus is in a list of the Git view, whose text is read-only.
    pub(super) fn in_git_list(&self) -> bool {
        self.in_git_status() || self.in_log()
    }

    fn status_index(&self) -> Option<usize> {
        self.files.iter().position(|file| file.git_status().is_some())
    }

    fn status(&self) -> Option<&Status> {
        self.files.iter().find_map(File::git_status)
    }

    /// Returns the stopped step that has changed a file, if `*git*` shows it.
    pub(super) fn step_around(&self, path: &str) -> Option<&Stopped> {
        let repository = self.status()?.repository();
        let is_own = |file: &ChangedFile| full(&repository.folder, &file.path) == path;
        repository.stopped.as_ref().filter(|_| repository.files.iter().any(is_own))
    }

    /// Runs a command of the Git view.
    pub(super) fn run_in_git(&mut self, command: Command) -> Vec<Effect> {
        match command {
            Command::GitStatus => {
                let folder = self.folder().unwrap_or(".").to_owned();
                self.git_view.shows = true;
                return self.ask_for_state(folder);
            }
            Command::GitFinish => return self.finish_message(),
            Command::GitCancel => {
                self.cancel_message();
                return Vec::new();
            }
            Command::GitStop => return self.stop_step(),
            _ if self.in_commit() => self.run_in_commit(command),
            _ if self.in_log() => return self.run_in_log(command),
            _ if !self.in_git_status() => self.message = ONLY_HERE.into(),
            Command::GitLog => return self.open_log(),
            Command::GitLogMore => self.message = log::ONLY_IN_LOG.into(),
            Command::GitPush => return self.ask_for_server(Deal::Push),
            Command::GitFetch => return self.ask_for_server(Deal::Fetch),
            Command::GitPull => return self.ask_for_server(Deal::Pull),
            Command::GitSwitch => return self.ask_for_branch(BranchDeal::Switch),
            Command::GitCreate => {
                return self.ask_for_branch(BranchDeal::Create { switches: true });
            }
            Command::GitCreateOnly => {
                return self.ask_for_branch(BranchDeal::Create { switches: false });
            }
            Command::GitRename => return self.ask_for_branch(BranchDeal::Rename),
            Command::GitDelete => return self.ask_for_branch(BranchDeal::Delete),
            Command::GitStash => self.ask_to_stash(),
            Command::GitContinue => return self.resume(StopAct::Continue),
            Command::GitSkip => return self.resume(StopAct::Skip),
            Command::GitAbort => return self.resume(StopAct::Abort),
            Command::GitStashApply => return self.act_on_stash(StashDeal::Apply),
            Command::GitStashPop => return self.act_on_stash(StashDeal::Pop),
            Command::GitStashDrop => return self.act_on_stash(StashDeal::Drop),
            Command::GitOutput => self.read_output(),
            Command::GitStage => return self.arrange_here(StageAct::Stage),
            Command::GitUnstage => return self.arrange_here(StageAct::Unstage),
            Command::GitDiscard
                if self.selected_lines().is_empty() && self.stash_here().is_some() =>
            {
                return self.act_on_stash(StashDeal::Drop);
            }
            Command::GitDiscard => return self.arrange_here(StageAct::Discard),
            Command::GitUnfold => return self.unfold_change(),
            Command::GitVisit => return self.visit_change(),
            Command::GitRefresh => return self.refresh_status(),
            Command::GitCommit => return self.ask_for_draft(CommitContent::Staged),
            Command::GitAmend => return self.ask_for_draft(CommitContent::Amended),
            _ => return self.go_to_change(command == Command::GitNext),
        }
        Vec::new()
    }

    fn ask_for_state(&mut self, folder: String) -> Vec<Effect> {
        let open = self.status().map_or_default(Status::open);
        self.git_view.newest = self.next_call;
        vec![self.send(Call::Repository { folder, open }, Waiting::Git(GitCall::State))]
    }

    /// Reads the state of the repository in the `*git*` buffer again.
    pub(super) fn refresh_status(&mut self) -> Vec<Effect> {
        let folder = self.status().map(|status| status.repository().folder.clone());
        folder.map_or_default(|folder| self.ask_for_state(folder))
    }

    pub(super) fn receive_git(
        &mut self,
        id: u64,
        call: GitCall,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        match (call, result) {
            (GitCall::State, result) if id == self.git_view.newest => {
                return self.receive_state(result);
            }
            (GitCall::Log { count, shows }, result) => self.receive_log(id, (count, shows), result),
            (GitCall::Show { has_focus }, result) => {
                self.receive_whole_commit(id, has_focus, result);
            }
            (GitCall::Arrange(own), result) => return self.receive_arranged(own, result),
            (GitCall::Draft { content, is_again }, Ok(Answer::Draft(draft))) => {
                if is_again {
                    self.renew_message(draft);
                } else {
                    self.receive_draft(content, draft);
                }
            }
            (GitCall::Commit, result) => return self.receive_committed(result),
            (GitCall::LastDiscard { folder }, result) => self.receive_last_discard(folder, result),
            (GitCall::Undo(own), result) => return self.receive_undone(own, result),
            (GitCall::Remotes { deal, folder }, result) => {
                return self.receive_remotes(id, (deal, folder), result);
            }
            (GitCall::Server(own), result) => return self.receive_step(own, result),
            (GitCall::Join(own), result) => return self.receive_joined(own, result),
            (GitCall::Branches { deal, folder, here }, result) => {
                return self.receive_branches(id, (deal, folder, here), result);
            }
            (GitCall::Local(own), result) => return self.receive_local_step(own, result),
            (GitCall::Draft { .. }, Err(problem)) => self.message = explain(&problem),
            (GitCall::State | GitCall::Draft { .. }, _) => {}
        }
        Vec::new()
    }

    fn receive_state(&mut self, result: Result<Answer, Problem>) -> Vec<Effect> {
        let shows = std::mem::take(&mut self.git_view.shows);
        let repository = match result {
            Ok(Answer::Repository(repository)) => *repository,
            Ok(_) => return Vec::new(),
            Err(problem) => {
                self.message = explain(&problem);
                if self.message.contains("not a git repository") {
                    self.message = "This folder is not in a Git repository".into();
                }
                return Vec::new();
            }
        };
        let index = self.status_index();
        let marks_lines = self.is_searching() || self.asks_for_letters();
        if index == Some(self.current) && marks_lines {
            // The matches and the labels belong to the lines that are visible now.
            self.git_view.is_old = true;
            return Vec::new();
        }
        let old = self.status().cloned();
        match index {
            Some(index) => self.files[index].renew_status(repository),
            None if shows => {
                let status = Status::new(repository);
                let text = Text::from(status.text().as_str());
                self.files.push(File::of_git(GitBuffer::Status(Box::new(status)), locked(text)));
            }
            None => return Vec::new(),
        }
        if shows && self.prompt.is_some() {
            self.git_view.is_late = true;
        } else if shows {
            self.show_status();
        }
        let moved = old.zip(self.status()).is_some_and(|(old, new)| log::has_moved(&old, new));
        if moved { self.renew_log() } else { Vec::new() }
    }

    fn show_status(&mut self) {
        if let Some(index) = self.status_index() {
            self.in_pane = false;
            self.show(index);
        }
    }

    /// Shows the buffer that waited for a prompt to close, or reads the state again that has
    /// changed during a search or a jump.
    pub(super) fn show_late_status(&mut self) -> Vec<Effect> {
        if self.prompt.is_some() {
            return Vec::new();
        }
        if std::mem::take(&mut self.git_view.is_late) {
            self.show_status();
        }
        if std::mem::take(&mut self.git_view.is_old) { self.refresh_status() } else { Vec::new() }
    }

    /// Returns the lines with selected text. The line after a selected line break does not count.
    fn selected_lines(&self) -> Vec<RangeInclusive<usize>> {
        let document = self.document();
        let text = document.text();
        let selected = document.selections().iter().filter(|selection| !selection.is_empty());
        let lines = selected.map(|selection| {
            let range = selection.range();
            let (first, last) = (text.place(range.start), text.place(range.end));
            first.line..=last.line - usize::from(last.column == 0)
        });
        lines.collect()
    }

    fn arrange_here(&mut self, act: StageAct) -> Vec<Effect> {
        let lines = self.selected_lines();
        let line = self.document().text().place(self.file().cursor()).line;
        let Some(status) = self.file().git_status() else { return Vec::new() };
        let chosen = if lines.is_empty() { status.choose_at(line) } else { status.choose(lines) };
        let folder = status.repository().folder.clone();
        let parts = match chosen.and_then(|parts| fitting(act, parts)) {
            Ok(parts) => parts,
            Err(reason) => {
                self.message = reason;
                return Vec::new();
            }
        };
        let about = describe(status, act, &parts);
        let marked = parts.iter().find(|part| {
            let file = status.find_file(part.area, &part.path);
            let marks = ChangeState::Conflict { has_marks: true };
            act == StageAct::Stage && file.is_some_and(|file| file.state == marks)
        });
        let question = match (act, marked) {
            (StageAct::Discard, _) => Some(format!("{}? (y/n) ", question(status, &parts))),
            (_, Some(part)) => Some(format!(
                "{} still has conflict marks. Stage it? (y/n) ",
                plain_name(&part.path)
            )),
            _ => None,
        };
        let is_changed = |part: &&ChosenPart| {
            let index = self.with_path(&full(&folder, &part.path));
            act != StageAct::Unstage && index.is_some_and(|index| self.files[index].is_modified())
        };
        if let Some(part) = parts.iter().find(is_changed) {
            self.message = format!("Save {} first", plain_name(&part.path));
            return Vec::new();
        }
        let own = Arrangement { folder, act, parts, about };
        if let Some(label) = question {
            self.ask(label, Purpose::Git(GitQuestion::Arrange(own)));
            return Vec::new();
        }
        self.end_selection();
        self.perform_in_git(GitAct::Arrange(own))
    }

    pub(super) fn perform_in_git(&mut self, act: GitAct) -> Vec<Effect> {
        match act {
            GitAct::Arrange(own) => {
                let Arrangement { folder, act, parts, .. } = own.clone();
                let call = Call::Arrange { folder, act, parts };
                vec![self.send(call, Waiting::Git(GitCall::Arrange(own)))]
            }
            GitAct::Commit => self.finish_message(),
            GitAct::Undo(own) => self.take_back_in_git(own),
            GitAct::Server(own) => self.start_step(own),
            GitAct::Join(own) => self.join(own),
            // The user can have written something since the question about the trust.
            GitAct::Local(own) => self.start_when_saved(own),
        }
    }

    /// Runs the action of a question after a yes.
    pub(super) fn agree_in_git(&mut self, question: GitQuestion) -> Vec<Effect> {
        match question {
            GitQuestion::Arrange(own) => {
                self.end_selection();
                self.perform_in_git(GitAct::Arrange(own))
            }
            GitQuestion::CommitAll => self.ask_for_draft(CommitContent::Tracked),
            GitQuestion::AmendPushed(draft) => {
                self.open_message(CommitContent::Amended, *draft);
                Vec::new()
            }
            GitQuestion::Undo(own) => self.take_back_in_git(own),
            GitQuestion::Local(own) => self.start_local_step(own),
            GitQuestion::SaveFirst(own) => self.save_before(own),
            GitQuestion::Stash(own) => {
                self.ask_with_stash(own);
                Vec::new()
            }
            GitQuestion::Conflict(act) => self.solve_conflict(act),
            GitQuestion::Server(own) => self.start_step(own),
            GitQuestion::Join(own) => self.join(own),
            GitQuestion::Elsewhere(own) => {
                self.ask_elsewhere(own);
                Vec::new()
            }
            GitQuestion::Force(own) => {
                self.ask_for_force(own);
                Vec::new()
            }
            GitQuestion::ForceTo { label, own } => {
                self.ask(label, Purpose::Git(GitQuestion::Server(own)));
                Vec::new()
            }
        }
    }

    fn receive_arranged(
        &mut self,
        own: Arrangement,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        match result {
            Ok(answer) => {
                self.message = own.about;
                let Arrangement { folder, parts, .. } = own;
                let paths = parts.into_iter().map(|part| part.path).collect();
                self.git_view.undo = match answer {
                    Answer::Discarded { id } => Some(Undo::Discard { folder, id, paths }),
                    _ => None,
                };
            }
            Err(Problem::Outdated) => {
                self.message =
                    "The files are different now. Nothing has changed, look again".into();
            }
            Err(problem) => {
                self.receive_refusal(problem, Blocked::Git(Box::new(GitAct::Arrange(own))));
            }
        }
        self.refresh_status()
    }

    /// Folds or unfolds the change at the cursor.
    fn unfold_change(&mut self) -> Vec<Effect> {
        let file = self.file_mut();
        let old = file.document.text().place(file.cursor());
        let Some(status) = file.status_mut() else { return Vec::new() };
        let (toggled, line) = status.toggle(old.line);
        if toggled == Toggled::Nothing {
            let is_folder = matches!(status.target(old.line, 0), Some(Target::Folder { .. }));
            self.message =
                if is_folder { "RET lists this folder" } else { "Nothing to unfold here" }.into();
            return Vec::new();
        }
        file.write_status(old, line);
        self.marking = false;
        if toggled == Toggled::NeedsDiff { self.refresh_status() } else { Vec::new() }
    }

    /// Moves to the next file, block or commit. An open pane then shows the commit.
    fn go_to_change(&mut self, is_down: bool) -> Vec<Effect> {
        let line = self.document().text().place(self.file().cursor()).line;
        let next = self.file().git_status().and_then(|status| status.next(line, is_down));
        let Some(next) = next else {
            self.message = if is_down { "No more changes" } else { "No changes above" }.into();
            return Vec::new();
        };
        self.glide_to(next);
        self.follow_commit()
    }

    fn glide_to(&mut self, line: usize) {
        self.tracker.glide();
        let start = self.document().text().line_start(line);
        let anchor = self.document().selections().primary().anchor;
        let anchor = if self.marking { anchor } else { start };
        let file = self.file_mut();
        file.document.select(&Selections::new(vec![Selection { anchor, head: start }]));
        file.follows = true;
    }

    /// Opens the file at the line of the cursor, lists the folder, or shows the commit.
    fn visit_change(&mut self) -> Vec<Effect> {
        let Place { line, column } = self.document().text().place(self.file().cursor());
        let Some(status) = self.file().git_status() else { return Vec::new() };
        let folder = &status.repository().folder;
        match status.target(line, column) {
            None => {
                self.message = "No file here".into();
                Vec::new()
            }
            Some(Target::Commit { id }) => {
                let folder = folder.clone();
                self.ask_for_commit(folder, GitStep::Show { id }, true)
            }
            Some(Target::Stash { id }) => {
                let folder = folder.clone();
                self.ask_for_commit(folder, GitStep::ShowStash { id }, true)
            }
            Some(Target::Gone { path }) => {
                self.message = format!("{} is deleted", plain_name(&path));
                Vec::new()
            }
            Some(Target::Folder { path }) => {
                let call = Call::List { path: full(folder, &path) };
                vec![self.send(call, Waiting::Folder(Reading::Show { on: None }))]
            }
            Some(Target::Conflict { path }) => {
                let path = full(folder, &path);
                let Some(index) = self.with_path(&path) else {
                    return vec![self.send(Call::Open { path }, Waiting::Open(Opening::Conflict))];
                };
                self.go_to_conflict(index);
                Vec::new()
            }
            Some(Target::File { path, line, column }) => {
                let (path, place) = (full(folder, &path), Place { line, column });
                let Some(index) = self.with_path(&path) else {
                    let waiting = Waiting::Open(Opening::Link(place));
                    return vec![self.send(Call::Open { path }, waiting)];
                };
                self.go_to_place(index, place);
                Vec::new()
            }
        }
    }
}

impl File {
    pub(super) fn git_status(&self) -> Option<&Status> {
        self.git.as_deref()?.status()
    }

    /// Takes a newer state of the repository. The cursor stays at its change, or goes to the one
    /// beside it.
    fn renew_status(&mut self, repository: Repository) {
        let old = self.document.text().place(self.cursor());
        let Some(status) = self.status_mut() else { return };
        let mark = status.mark(old.line);
        if status.renew(repository) {
            let line = status.find(&mark);
            self.write_status(old, line);
        }
    }
}

pub(super) fn many(count: u64, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

/// Creates an option of a question.
fn offer(letter: char, name: &str, help: &str, act: GitQuestion) -> Pick {
    Pick { letter, name: name.into(), help: help.into(), applies: true, act }
}

/// Returns the full path of a file in the repository.
fn full(folder: &str, own: &str) -> String {
    path::join(folder, &own.replace('/', path::separator(folder)))
}

/// Leaves out the changes that an act does not work on, or returns the reason why none is left.
fn fitting(act: StageAct, mut parts: Vec<ChosenPart>) -> Result<Vec<ChosenPart>, String> {
    let is_staged = |part: &ChosenPart| part.area == Area::Staged;
    match act {
        StageAct::Stage => parts.retain(|part| !is_staged(part)),
        StageAct::Unstage => parts.retain(is_staged),
        StageAct::Discard if parts.iter().any(is_staged) && !parts.iter().all(is_staged) => {
            return Err("Select either staged or unstaged changes".into());
        }
        StageAct::Discard => {}
    }
    match act {
        StageAct::Stage if parts.is_empty() => Err("This is staged already".into()),
        StageAct::Unstage if parts.is_empty() => Err("This is not staged".into()),
        _ => Ok(parts),
    }
}

/// Returns the names of some files for a sentence. The minibuffer has one line, so only the first
/// ones have a name.
fn names<'a>(files: impl Iterator<Item = &'a ChangedFile>) -> String {
    named(files.map(shown_name))
}

fn named(names: impl Iterator<Item = String>) -> String {
    let mut names: Vec<String> = names.collect();
    if names.len() > 3 {
        let more = names.len() - 2;
        names.truncate(2);
        names.push(format!("{more} more files"));
    }
    list(&names, "and")
}

/// Returns the changed files of some parts, in the same order.
fn files_of<'a>(
    status: &'a Status,
    parts: &'a [ChosenPart],
) -> impl Iterator<Item = &'a ChangedFile> {
    parts.iter().filter_map(|part| status.find_file(part.area, &part.path))
}

/// Returns the number of lines in a part of a file with its name, if this is the only part.
fn lines_of(status: &Status, parts: &[ChosenPart]) -> Option<String> {
    let [part] = parts else { return None };
    let count = status.count(part)?;
    Some(format!(
        "{count} {} in {}",
        if count == 1 { "line" } else { "lines" },
        plain_name(&part.path)
    ))
}

/// Returns the message after an act.
fn describe(status: &Status, act: StageAct, parts: &[ChosenPart]) -> String {
    let what = lines_of(status, parts).unwrap_or_else(|| names(files_of(status, parts)));
    match act {
        StageAct::Stage => format!("Staged {what}"),
        StageAct::Unstage => format!("Unstaged {what}"),
        StageAct::Discard => format!("Discarded {what}. A copy stays for 30 days"),
    }
}

/// Returns the question before a discard, without its end.
fn question(status: &Status, parts: &[ChosenPart]) -> String {
    if let Some(lines) = lines_of(status, parts) {
        return format!("Discard {lines}");
    }
    let named = |wanted: &dyn Fn(&ChangeState, bool) -> bool| {
        let own = files_of(status, parts).zip(parts);
        let own = own.filter(|(file, part)| wanted(&file.state, part.lines.is_none()));
        let own: Vec<_> = own.map(|(file, _)| file).collect();
        (!own.is_empty()).then(|| names(own.into_iter()))
    };
    let is_new = |state: &ChangeState, is_whole: bool| {
        is_whole && matches!(state, ChangeState::New | ChangeState::NewFolder)
    };
    let is_deleted = |state: &ChangeState, _: bool| *state == ChangeState::Deleted;
    let clauses = [
        named(&|state, is_whole| !is_new(state, is_whole) && !is_deleted(state, is_whole))
            .map(|names| format!("discard the changes in {names}")),
        named(&is_deleted).map(|names| format!("restore {names}")),
        named(&is_new).map(|names| format!("move {names} to the recycle bin")),
    ];
    let clauses: Vec<_> = clauses.into_iter().flatten().collect();
    let text = list(&clauses, "and");
    text[..1].to_uppercase() + &text[1..]
}
