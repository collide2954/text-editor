use text_editor_protocol::{Answer, Call, FileId, Problem};

use super::dired::Reading;
use super::prompts::Purpose;
use super::{Cover, Editor, Effect, Opening, Waiting};
use crate::file::File;
use crate::path;

/// A named buffer that a pane can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buffer {
    /// The index of an open file.
    File(usize),
    Terminal,
    Help,
    Completions,
    Trust,
    /// The view of a plugin in the pane below the file.
    View(u64),
}

impl Waiting {
    /// Whether the answer replaces the visible file.
    pub(super) const fn shows_file(&self) -> bool {
        matches!(
            self,
            Self::Open(
                Opening::Show
                    | Opening::Definition { .. }
                    | Opening::Link(_)
                    | Opening::Match { .. }
                    | Opening::Restored { .. }
            ) | Self::Folder(Reading::Show { .. })
        )
    }
}

impl Editor {
    pub(super) fn index(&self, id: FileId) -> Option<usize> {
        self.files.iter().position(|file| file.id() == Some(id))
    }

    pub(super) fn with_path(&self, path: &str) -> Option<usize> {
        let has_path = |file: &File| !file.is_scratch() && file.results.is_none();
        self.files.iter().position(|file| has_path(file) && file.path() == path)
    }

    pub fn open(&mut self, path: &str) -> Vec<Effect> {
        if let Some(index) = self.with_path(path) {
            self.show(index);
            return self.refresh();
        }
        let mut effects = if self.ended.is_some() { self.start_host() } else { Vec::new() };
        let call = Call::Open { path: path.to_owned() };
        effects.push(self.send(call, Waiting::Open(Opening::Show)));
        effects
    }

    /// Whether a file or a folder is about to replace the visible one. If a prompt, a search or a key
    /// sequence is open, it gets its keys first, and the file shows at its end.
    pub(super) fn is_opening(&self) -> bool {
        let is_busy = self.prompt.is_some() || self.is_in_command();
        !is_busy && self.waiting.values().any(Waiting::shows_file)
    }

    /// Keeps the visible file, whatever is about to replace it.
    pub(super) fn cancel_opening(&mut self) -> Vec<Effect> {
        if !self.is_opening() {
            return Vec::new();
        }
        for waiting in self.waiting.values_mut().filter(|waiting| waiting.shows_file()) {
            *waiting = match waiting {
                Waiting::Open(_) => Waiting::Open(Opening::Canceled),
                _ => Waiting::GivenUp,
            };
        }
        self.cancel_session()
    }

    /// Closes a file on the host that has opened after its cancel.
    pub(super) fn close_canceled(&mut self, result: &Result<Answer, Problem>) -> Vec<Effect> {
        match result {
            Ok(Answer::Opened { file, .. }) if self.index(*file).is_none() => {
                vec![self.send(Call::Close { file: *file }, Waiting::Nothing)]
            }
            _ => Vec::new(),
        }
    }

    /// Reports that an opened file does not exist yet. `folder` is the missing folder around it.
    pub(super) fn hear_new(&mut self, file: FileId, folder: Option<String>) {
        let is_known = self.hear_missing(file) || self.misses_in_session(file);
        if is_known || self.file().id() != Some(file) || !self.message.is_empty() {
            return;
        }
        self.message = match folder {
            Some(folder) => format!("New file. A save creates the folder {folder}"),
            None => "New file".into(),
        };
    }

    /// Returns the branch of the open file or listing whose folder is the nearest one to a path. The mode
    /// line of a new file shows it at once, so that its fields do not move when the host tells it.
    pub(super) fn branch_near(&self, path: &str) -> Option<String> {
        let near = |file: &File| {
            let (folder, branch) = match &file.listing {
                Some(listing) => (listing.path(), &listing.branch),
                None => (path::folder(file.path())?, &file.branch),
            };
            path::inside(folder, path)?;
            Some((folder.len(), branch.clone()?))
        };
        self.files.iter().filter_map(near).max().map(|(_, branch)| branch)
    }

    /// Adds a file that the host has opened, and returns its index. If the path is already open,
    /// the old file is kept and the new one is closed on the host.
    pub(super) fn add(&mut self, id: FileId, path: String, text: &str) -> (usize, Vec<Effect>) {
        let Some(index) = self.with_path(&path) else {
            let branch = self.branch_near(&path);
            let mut file = File::new(id, path, text);
            file.branch = branch;
            self.offer(file.name());
            self.files.push(file);
            let index = self.files.len() - 1;
            let restored = self.restore(id, index);
            let mut effects = self.bind_opened(index);
            effects.splice(0..0, restored);
            return (index, effects);
        };
        if self.files[index].id() == Some(id) {
            return (index, Vec::new());
        }
        (index, vec![self.send(Call::Close { file: id }, Waiting::Nothing)])
    }

    /// Shows a file in the pane of the current one.
    pub(super) fn show(&mut self, index: usize) {
        if !self.in_pane {
            // The search belongs to the previous file, which has closed after a save.
            self.close_search();
            self.close_replacement();
            self.close_letters();
        }
        let old = self.current;
        let (rows, cells) = (self.file().view.rows, self.file().view.cells);
        if index != old {
            self.files[old].leave(self.panes.current);
            self.files[index].enter(self.panes.current);
        }
        self.put_in_front(index);
        let file = self.file_mut();
        (file.view.rows, file.view.cells) = (rows, cells);
        if self.files[old].is_scratch() {
            self.drop_scratch();
        }
    }

    /// Removes `*scratch*` if it is empty and no pane shows it.
    pub(super) fn drop_scratch(&mut self) {
        let is_unused =
            |file: &File| file.is_scratch() && !file.is_modified() && !file.is_visible();
        if let Some(old) = self.files.iter().position(is_unused) {
            let file = self.files.remove(old);
            self.end_journal(file);
            self.current -= usize::from(self.current > old);
        }
    }

    /// Makes the file in the current pane the one for the commands.
    pub(super) fn put_in_front(&mut self, index: usize) {
        self.current = index;
        self.marking = false;
        self.close_list();
        self.places = None;
        self.turn += 1;
        let turn = self.turn;
        let file = self.file_mut();
        file.shown = turn;
        file.follows = false;
    }

    /// Returns the indexes of the other files that match the input, with the best match first.
    pub(super) fn others(&self, input: &str) -> Vec<usize> {
        let input = input.to_lowercase();
        let name = |index: usize| self.files[index].label().to_lowercase();
        let mut found: Vec<_> = (0..self.files.len())
            .filter(|&index| index != self.current)
            .filter(|&index| {
                let file = &self.files[index];
                [file.path(), file.label()].iter().any(|text| text.to_lowercase().contains(&input))
            })
            .collect();
        found.sort_by_key(|&index| {
            (self.files[index].is_visible(), std::cmp::Reverse(self.files[index].shown))
        });
        found.sort_by_key(|&index| {
            let name = name(index);
            (name != input, !name.starts_with(&input), !name.contains(&input))
        });
        found
    }

    pub(super) fn ask_for_file(&mut self) {
        if self.buffers("").is_empty() {
            self.message = "No other file is open".into();
        } else {
            self.ask("Switch to: ".into(), Purpose::SwitchFile);
        }
    }

    /// Returns the buffers that match the input, without the current one and with the best match
    /// first.
    pub(super) fn buffers(&self, input: &str) -> Vec<Buffer> {
        let mut found: Vec<_> = self.others(input).into_iter().map(Buffer::File).collect();
        let input = input.to_lowercase();
        let own = match self.cover {
            _ if !self.in_pane => Buffer::File(self.current),
            Some(Cover::Preview | Cover::Diff | Cover::Commit) => Buffer::File(self.current),
            None | Some(Cover::Output) => Buffer::Terminal,
            Some(Cover::Help) => Buffer::Help,
            Some(Cover::Completions) => Buffer::Completions,
            Some(Cover::Trust) => Buffer::Trust,
            Some(Cover::View(number)) => Buffer::View(number),
        };
        let others = [
            (Buffer::File(self.current), !self.file().is_scratch() || self.is_modified()),
            (Buffer::Terminal, self.terminal.is_some()),
            (Buffer::Help, self.covers.help.is_some()),
            (Buffer::Completions, self.covers.completions.is_some()),
            (Buffer::Trust, self.covers.trust.is_some()),
        ];
        let views = self.covers.views.keys().map(|number| (Buffer::View(*number), true));
        let others = others.into_iter().chain(views);
        let others = others.filter(|(buffer, is_there)| *is_there && *buffer != own);
        found.extend(
            others
                .map(|(buffer, _)| buffer)
                .filter(|buffer| self.label(*buffer).to_lowercase().contains(&input)),
        );
        found.sort_by_key(|buffer| {
            let name = self.label(*buffer).to_lowercase();
            (name != input, !name.starts_with(&input), !name.contains(&input))
        });
        found
    }

    pub(super) fn label(&self, buffer: Buffer) -> &str {
        match buffer {
            Buffer::File(index) => self.files[index].label(),
            Buffer::Terminal => "*terminal*",
            Buffer::Help => "*help*",
            Buffer::Completions => "*Completions*",
            Buffer::Trust => "*trust*",
            Buffer::View(number) => self.covers.views.get(&number).map_or("", |own| &own.view.name),
        }
    }

    /// Returns the path of a file, or the description of any other buffer.
    pub(super) fn about(&self, buffer: Buffer) -> &str {
        match buffer {
            Buffer::File(index) => self.files[index].about(),
            Buffer::Terminal => "The terminal",
            Buffer::Help => "The last documentation shown",
            Buffer::Completions => "The last list of completions",
            Buffer::Trust => "The question that needs an answer",
            Buffer::View(number) => {
                self.covers.views.get(&number).map_or("", |own| &own.view.plugin_name)
            }
        }
    }

    pub(super) fn go_to_buffer(&mut self, buffer: Buffer) -> Vec<Effect> {
        match buffer {
            Buffer::File(index) => {
                self.in_pane = false;
                self.show(index);
                return self.refresh();
            }
            Buffer::Terminal => return self.open_terminal(),
            Buffer::Help => self.read_in(Cover::Help),
            Buffer::Completions => self.read_in(Cover::Completions),
            Buffer::Trust => self.read_in(Cover::Trust),
            Buffer::View(number) => self.read_in(Cover::View(number)),
        }
        Vec::new()
    }

    /// Shows the file that was opened during a prompt, after the prompt has closed.
    pub(super) fn show_late(&mut self) {
        if self.prompt.is_none()
            && let Some(index) = self.late.take().and_then(|path| self.with_path(&path))
        {
            self.show(index);
        }
    }

    pub(super) fn close(&mut self, file: Option<FileId>) -> Vec<Effect> {
        // Without an ID, this closes the current buffer, which is a listing or `*scratch*`.
        let old = file.map_or(Some(self.current), |file| self.index(file));
        let is_there =
            |old: &usize| !self.files[*old].is_scratch() || self.files[*old].is_modified();
        let Some(old) = old.filter(is_there) else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let waiting = file.filter(|_| self.files[old].waits_to_be_written());
        if waiting.is_none() {
            self.show_saved(old);
        }
        let mut effects = waiting.map_or_default(|id| self.write(id, false));
        effects.extend(self.tell_closed(old));
        self.remove(old);
        effects.extend(file.map(|file| self.send(Call::Close { file }, Waiting::Nothing)));
        effects
    }

    /// Removes a buffer. In place of the current one, this shows the last one before it.
    pub(super) fn remove(&mut self, old: usize) {
        if self.files.len() == 1 {
            self.files.push(File::default());
        }
        if old == self.current {
            let next = self.others("").first().copied().unwrap_or_default();
            self.show(next);
        }
        // The other panes with the file show the last one that no pane shows.
        for pane in self.files[old].panes().collect::<Vec<_>>() {
            let other = |index: &usize| *index != old;
            let next = (0..self.files.len())
                .filter(other)
                .max_by_key(|&index| (!self.files[index].is_visible(), self.files[index].shown));
            self.files[old].leave(pane);
            if let Some(next) = next {
                self.files[next].split(pane);
            }
        }
        let file = self.files.remove(old);
        self.current -= usize::from(self.current > old);
        if file.results.is_some() {
            self.bind_all();
        }
        self.end_journal(file);
    }

    /// Returns the warning about unsaved changes for the quit prompt, if there are any.
    pub(super) fn unsaved(&self) -> Option<String> {
        let unsaved: Vec<_> = self.files.iter().filter(|file| file.is_unsaved()).collect();
        // Without a host, this does not discard the changes.
        let is_kept = |file: &&File| file.is_modified() && file.is_stored();
        let is_kept = self.ended.is_some() && unsaved.iter().all(is_kept);
        let (warning, them) = match &unsaved[..] {
            [] => return None,
            [file] => (file.not_saved(), "it"),
            files => (format!("{} files are not saved", files.len()), "them"),
        };
        let but = if is_kept { ", but the next start can recover " } else { "" };
        Some(format!("{warning}{but}{}", if is_kept { them } else { "" }))
    }
}
