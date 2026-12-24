use text_editor_protocol::{Call, FileId};

use super::{Editor, Effect, Opening, Purpose, Waiting};
use crate::file::File;

impl Editor {
    pub(super) fn index(&self, id: FileId) -> Option<usize> {
        self.files.iter().position(|file| file.id() == Some(id))
    }

    pub(super) fn with_path(&self, path: &str) -> Option<usize> {
        self.files.iter().position(|file| file.id().is_some() && file.path() == path)
    }

    pub fn open(&mut self, path: &str) -> Vec<Effect> {
        if let Some(index) = self.with_path(path) {
            self.show(index);
            return Vec::new();
        }
        vec![self.send(Call::Open { path: path.to_owned() }, Waiting::Open(Opening::Show))]
    }

    /// Takes a file that the host has opened, and says where it is.
    pub(super) fn add(&mut self, id: FileId, path: String, text: &str) -> (usize, Vec<Effect>) {
        let Some(index) = self.with_path(&path) else {
            let file = File::new(id, path, text);
            self.offer(file.name());
            self.files.push(file);
            return (self.files.len() - 1, Vec::new());
        };
        if self.files[index].id() == Some(id) {
            return (index, Vec::new());
        }
        (index, vec![self.send(Call::Close { file: id }, Waiting::Nothing)])
    }

    pub(super) fn show(&mut self, mut index: usize) {
        let old = self.current;
        let view = self.file().view;
        if index != old && self.file().id().is_none() && !self.file().is_modified() {
            self.files.remove(old);
            index -= usize::from(index > old);
        }
        self.current = index;
        self.marking = false;
        self.close_list();
        self.places = None;
        self.turn += 1;
        let turn = self.turn;
        let file = self.file_mut();
        file.shown = turn;
        file.follows = false;
        (file.view.rows, file.view.cells) = (view.rows, view.cells);
    }

    /// The other files that match a text, with the best one first.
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
        found.sort_by_key(|&index| std::cmp::Reverse(self.files[index].shown));
        found.sort_by_key(|&index| {
            let name = name(index);
            (name != input, !name.starts_with(&input), !name.contains(&input))
        });
        found
    }

    pub(super) fn ask_for_file(&mut self) {
        match self.others("").first() {
            Some(&index) => {
                let label = format!("Go to file (default {}): ", self.files[index].label());
                self.ask(label, Purpose::SwitchFile);
            }
            None => self.message = "No other file is open".into(),
        }
    }

    /// Shows the file that was opened during a prompt.
    pub(super) fn show_late(&mut self) {
        if self.prompt.is_none()
            && let Some(index) = self.late.take().and_then(|file| self.index(file))
        {
            self.show(index);
        }
    }

    pub(super) fn close(&mut self, file: Option<FileId>) -> Vec<Effect> {
        let old = self.files.iter().position(|other| other.id() == file);
        let is_there = |old: &usize| file.is_some() || self.files[*old].is_modified();
        let Some(old) = old.filter(is_there) else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let waiting = file.filter(|_| self.files[old].waits_to_be_written());
        let mut effects = waiting.map_or_default(|id| self.write(id, false));
        if self.files.len() == 1 {
            self.files.push(File::default());
        }
        if old == self.current {
            let next = self.others("").first().copied().unwrap_or_default();
            self.show(next);
        }
        self.files.remove(old);
        self.current -= usize::from(self.current > old);
        effects.extend(file.map(|file| self.send(Call::Close { file }, Waiting::Nothing)));
        effects
    }

    /// What is asked before unsaved changes are lost.
    pub(super) fn unsaved(&self) -> Option<String> {
        let mut unsaved = self.files.iter().filter(|file| file.is_modified());
        let first = unsaved.next()?;
        Some(match unsaved.count() {
            0 => first.not_saved(),
            more => format!("{} files are not saved", more + 1),
        })
    }
}
