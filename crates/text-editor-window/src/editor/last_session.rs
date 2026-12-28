//! The last session: what a later window needs from this one, and the command that brings back the files
//! and the panes of an earlier one.

use std::hash::{DefaultHasher, Hash, Hasher};

use text_editor_protocol::{Answer, Call, FileId, Problem, VERSION};

use super::{Editor, Effect, Opening, Waiting, explain};
use crate::file::File;
use crate::journal::JournalJob;
use crate::last_session::{LastSession, StoredFile, StoredPane};
use crate::panes::Node;
use crate::path;
use crate::question::list;

/// The last session while the host opens its files.
#[derive(Debug, Default)]
pub struct Restoring {
    session: LastSession,
    /// The path of each open file. The host can return another one than the stored one.
    paths: Vec<Option<String>>,
    /// The paths that this command has opened, which a cancel closes again.
    opened: Vec<String>,
    /// The files that no longer exist.
    missing: Vec<FileId>,
    /// The reasons why some files did not open.
    problems: Vec<String>,
    /// The number of answers that the host still owes.
    count: usize,
}

impl Editor {
    /// Returns the job that stores this session, if its files or its panes have changed. An editor without
    /// a file so far has nothing to store, and keeps the last session.
    pub(super) fn note_session(&mut self) -> Option<JournalJob> {
        let is_empty = !self.files.iter().any(has_path);
        if self.journaling.restoring.is_some() || is_empty && self.journaling.shape.is_none() {
            return None;
        }
        let shape = Some(self.shape());
        let is_same = self.journaling.shape == shape;
        if is_same && !std::mem::take(&mut self.journaling.is_due) {
            return None;
        }
        self.journaling.shape = shape;
        Some(JournalJob::StoreSession(self.session()))
    }

    /// Returns a number that changes with the files, their order and the panes, but not with a cursor.
    fn shape(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        (self.turn, &self.panes).hash(&mut hasher);
        self.files.iter().for_each(|file| file.path().hash(&mut hasher));
        hasher.finish()
    }

    fn session(&self) -> LastSession {
        let has_path = |index: &usize| has_path(&self.files[*index]);
        let mut order: Vec<_> = (0..self.files.len()).filter(has_path).collect();
        order.sort_by_key(|index| self.files[*index].shown);
        let files = order.iter().map(|index| &self.files[*index]);
        let files = files.map(|file| StoredFile {
            path: file.path().to_owned(),
            sight: file.stored_sight(None),
        });
        let panes = self.panes.stored(|pane| {
            let index = self.file_in(pane)?;
            Some(StoredPane {
                file: order.iter().position(|own| *own == index)?,
                sight: self.files[index].stored_sight(Some(pane)),
                is_current: pane == self.panes.current,
            })
        });
        LastSession { files: files.collect(), panes }
    }

    /// Opens the files of the last session. Their panes come back after the last answer of the host.
    pub(super) fn receive_session(&mut self, session: Option<LastSession>) -> Vec<Effect> {
        if self.journaling.restoring.is_some() {
            return Vec::new();
        }
        let Some(session) = session.filter(|session| !session.files.is_empty()) else {
            self.message = "No files from an earlier session".into();
            return Vec::new();
        };
        let mut effects = if self.ended.is_some() { self.start_host() } else { Vec::new() };
        let mut restoring = Restoring::default();
        for (index, StoredFile { path, .. }) in session.files.iter().enumerate() {
            let is_open = self.with_path(path).is_some();
            restoring.paths.push(is_open.then(|| path.clone()));
            if !is_open {
                let waiting = Waiting::Open(Opening::Restored { file: Some(index) });
                effects.push(self.send(Call::Open { path: path.clone() }, waiting));
                restoring.count += 1;
            }
        }
        // The host reports a missing file after its answer. The answer to this call comes later still.
        let waiting = Waiting::Open(Opening::Restored { file: None });
        effects.push(self.send(Call::Hello { version: VERSION }, waiting));
        restoring.count += 1;
        restoring.session = session;
        self.journaling.restoring = Some(Box::new(restoring));
        effects
    }

    pub(super) fn receive_restored(
        &mut self,
        file: Option<usize>,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let count = self.files.len();
        let mut effects = Vec::new();
        let mut problem = None;
        let index = match result {
            Ok(Answer::Opened { file, path, text }) => {
                let (index, own) = self.add(file, path, &text);
                effects = own;
                Some(index)
            }
            Ok(Answer::Folder(folder)) => {
                let index = self.add_folder(folder);
                effects = self.read_again(index, true);
                Some(index)
            }
            Ok(_) => None,
            Err(reason) => {
                problem = Some(explain(&reason));
                None
            }
        };
        let path = index.map(|index| self.files[index].path().to_owned());
        let is_new = self.files.len() > count;
        let Some(restoring) = &mut self.journaling.restoring else { return effects };
        restoring.count -= 1;
        if let Some(file) = file {
            let name = path::name(&restoring.session.files[file].path);
            restoring.problems.extend(problem.map(|reason| format!("{name}: {reason}")));
            restoring.opened.extend(path.clone().filter(|_| is_new));
            restoring.paths[file] = path;
        }
        effects
    }

    /// Whether a new file is one of the last session that no longer exists. Unsaved text keeps it open.
    pub(super) fn misses_in_session(&mut self, file: FileId) -> bool {
        let Some(index) = self.index(file) else { return false };
        let file = &self.files[index];
        let Some(restoring) = &mut self.journaling.restoring else { return false };
        let is_own = restoring.opened.iter().any(|path| path == file.path());
        if is_own && !file.is_modified() {
            restoring.missing.extend(file.id());
        }
        is_own
    }

    /// Closes the files that have opened so far.
    pub(super) fn cancel_session(&mut self) -> Vec<Effect> {
        let restoring = self.journaling.restoring.take();
        let opened = restoring.map_or_default(|restoring| restoring.opened);
        let mut effects = Vec::new();
        for path in opened {
            if let Some(index) = self.with_path(&path) {
                effects.extend(self.close_hidden(index));
            }
        }
        effects
    }

    /// Closes a file that no pane shows and that has no unsaved text.
    fn close_hidden(&mut self, index: usize) -> Vec<Effect> {
        let file = &self.files[index];
        if file.is_visible() || file.is_modified() {
            return Vec::new();
        }
        let id = file.id();
        self.remove(index);
        id.map(|file| self.send(Call::Close { file }, Waiting::Nothing)).into_iter().collect()
    }

    /// Shows the panes of the last session after its files have opened, and after the end of a prompt.
    pub(super) fn show_session(&mut self) -> Vec<Effect> {
        let is_busy = self.prompt.is_some() || self.is_in_command();
        let restoring = &mut self.journaling.restoring;
        let Some(restoring) = restoring.take_if(|own| own.count == 0 && !is_busy) else {
            return Vec::new();
        };
        let Restoring { session, paths, missing, problems, .. } = *restoring;
        let mut effects = Vec::new();
        let mut names = Vec::new();
        for file in missing {
            if let Some(index) = self.index(file) {
                names.push(self.files[index].name().to_owned());
                effects.extend(self.close_hidden(index));
            }
        }
        self.tell_misses(&names, problems);
        let indexes: Vec<_> =
            paths.into_iter().map(|path| path.and_then(|path| self.with_path(&path))).collect();
        for (file, index) in session.files.iter().zip(&indexes) {
            if let Some(index) = *index {
                self.turn += 1;
                self.files[index].shown = self.turn;
                self.files[index].return_to(&file.sight);
            }
        }
        let tree = session.panes.and_then(|tree| {
            tree.filter_map(&mut |pane| Some((*indexes.get(pane.file)?.as_ref()?, pane)))
        });
        // Without its pane, the file that was shown last gets the whole window.
        let last = || {
            let file = indexes.iter().rposition(Option::is_some)?;
            let sight = session.files[file].sight.clone();
            Some(Node::Pane((indexes[file]?, StoredPane { file, sight, is_current: true })))
        };
        if let Some(tree) = tree.or_else(last) {
            self.arrange(tree);
        }
        effects
    }

    /// Replaces the panes, and moves the keyboard focus to the current one.
    fn arrange(&mut self, tree: Node<(usize, StoredPane)>) {
        self.end_search();
        self.drop_command();
        self.in_pane = false;
        let (rows, cells) = (self.file().view.rows, self.file().view.cells);
        for file in &mut self.files {
            for pane in file.panes().collect::<Vec<_>>() {
                file.leave(pane);
            }
        }
        let panes = self.panes.restore(tree);
        for (pane, (index, stored)) in &panes {
            let file = &mut self.files[*index];
            file.split(*pane);
            file.in_pane(*pane, |file| file.return_to(&stored.sight));
        }
        // The current pane can be missing, for example because it had a view of a plugin.
        let current = panes.iter().max_by_key(|(_, (_, stored))| (stored.is_current, stored.file));
        let Some((pane, (index, _))) = current else { return };
        self.panes.current = *pane;
        self.files[*index].bring(*pane);
        self.put_in_front(*index);
        let file = self.file_mut();
        (file.view.rows, file.view.cells) = (rows, cells);
        self.drop_scratch();
        self.settle_panes();
    }

    /// Reports the files that did not come back.
    fn tell_misses(&mut self, missing: &[String], problems: Vec<String>) {
        let verb = if missing.len() == 1 { "exists" } else { "exist" };
        let missing =
            (!missing.is_empty()).then(|| format!("{} no longer {verb}", list(missing, "and")));
        // The names of the recovered files stay in the message.
        let old = Some(std::mem::take(&mut self.message)).filter(|old| !old.is_empty());
        let parts: Vec<_> = old.into_iter().chain(missing).chain(problems).collect();
        self.message = parts.join(". ");
    }
}

/// Whether a later window can open the buffer again.
fn has_path(file: &File) -> bool {
    file.id().is_some() || file.listing.is_some()
}
