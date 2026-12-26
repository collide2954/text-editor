//! The stash in the `*git*` buffer, with the prompts for its steps.

use text_editor_interface::text::plain_name;
use text_editor_protocol::{Area, GitStep, Stash, StashStep, Stashed, StepKind};

use super::step::LocalStep;
use super::undo::Undo;
use super::{GitQuestion, many, named, offer};
use crate::editor::prompts::{Prompt, Purpose};
use crate::editor::{Editor, Effect};
use crate::git_view::{Status, shown_name, stash_name};

/// An act on changes in the stash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StashDeal {
    Apply,
    Pop,
    Drop,
}

/// A prompt for the stash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stashing {
    /// The prompt for the message of new changes.
    Save { folder: String, with_untracked: bool },
    /// The prompt for the changes that an act needs.
    Choose { folder: String, deal: StashDeal, list: Vec<Stash> },
}

impl Stashing {
    pub const fn needs_choice(&self) -> bool {
        matches!(self, Self::Choose { .. })
    }

    /// Returns the index, the name and the title of each entry that matches an input.
    pub fn matches(&self, input: &str) -> Vec<(usize, String, String)> {
        let Self::Choose { list, .. } = self else { return Vec::new() };
        let input = input.to_lowercase();
        let own = list.iter().enumerate();
        let own = own.map(|(index, own)| (index, stash_name(index), plain_name(&own.title)));
        own.filter(|(_, name, title)| {
            let all = format!("{name} {}", title.to_lowercase());
            input.split_whitespace().all(|word| all.contains(word))
        })
        .collect()
    }
}

impl Editor {
    /// Returns the entry of the stash at the cursor in `*git*`, with its index.
    pub(super) fn stash_here(&self) -> Option<(usize, &Stash)> {
        let line = self.document().text().place(self.file().cursor()).line;
        self.file().git_status()?.stash(line)
    }

    /// Opens the question about untracked files, or the prompt for the message.
    pub(super) fn ask_to_stash(&mut self) {
        let Some(own) = self.status().map(Status::repository) else { return };
        let is_untracked = |area| area == Area::Untracked;
        let untracked = own.files.iter().filter(|file| is_untracked(file.area));
        let names: Vec<_> = untracked.map(shown_name).collect();
        let is_tracked = own.files.iter().any(|file| !is_untracked(file.area));
        let act = |with_untracked| {
            GitQuestion::Stash(Stashing::Save { folder: own.folder.clone(), with_untracked })
        };
        if own.last.is_none() {
            let branch = own.branch.as_deref().unwrap_or_default();
            self.message = format!("{branch} does not have a commit yet");
        } else if let Some(step) = own.stopped.as_ref().filter(|own| own.kind != StepKind::Rebase) {
            // The stash would end this step.
            self.message = format!("Finish the {} first", step.kind.name());
        } else if !is_tracked && names.is_empty() {
            let unsaved = self.about_unsaved(&own.folder);
            self.message = match unsaved {
                Some(unsaved) => format!("{unsaved}. Save it first"),
                None => "There are no changes for the stash".into(),
            };
        } else if !is_tracked {
            let label = format!("Stash the untracked {}? (y/n) ", named(names.into_iter()));
            self.ask(label, Purpose::Git(act(true)));
        } else if names.is_empty() {
            let GitQuestion::Stash(stashing) = act(false) else { return };
            self.ask_with_stash(stashing);
        } else {
            let help = "Leaves the untracked files where they are.";
            let count = many(names.len() as u64, "untracked file");
            let all = format!("also {count}");
            let offers = vec![
                offer('t', "the changes in tracked files", help, act(false)),
                offer('u', &all, &format!("Moves {} too.", named(names.into_iter())), act(true)),
            ];
            self.prompt = Some(Self::with_options("Stash", offers));
        }
    }

    pub(super) fn ask_with_stash(&mut self, own: Stashing) {
        let label = match &own {
            Stashing::Save { .. } => "Message for the stash: ",
            Stashing::Choose { deal: StashDeal::Apply, .. } => "Apply the stash: ",
            Stashing::Choose { deal: StashDeal::Pop, .. } => "Apply the stash and remove it: ",
            Stashing::Choose { deal: StashDeal::Drop, .. } => "Drop the stash: ",
        };
        let shows_list = own.needs_choice();
        let prompt = Prompt::new(label.into(), String::new(), Purpose::Stash(own));
        self.prompt = Some(if shows_list { prompt.with_pane() } else { prompt });
    }

    /// Runs an act on the entry at the cursor. Elsewhere, a prompt lists all entries.
    pub(super) fn act_on_stash(&mut self, deal: StashDeal) -> Vec<Effect> {
        let here = self.stash_here().map(|(index, _)| index);
        let Some(own) = self.status().map(Status::repository) else { return Vec::new() };
        let (folder, list) = (own.folder.clone(), own.stashes.clone());
        let own = Stashing::Choose { folder, deal, list };
        match here {
            Some(index) => return self.choose_stash(own, index),
            None if own.matches("").is_empty() => self.message = "The stash is empty".into(),
            None => self.ask_with_stash(own),
        }
        Vec::new()
    }

    /// Runs the act of a prompt on an entry. A question comes before a drop.
    pub(in crate::editor) fn choose_stash(&mut self, own: Stashing, index: usize) -> Vec<Effect> {
        let Stashing::Choose { folder, deal, list } = own else { return Vec::new() };
        let Some(Stash { id, title, .. }) = list.into_iter().nth(index) else { return Vec::new() };
        let name = stash_name(index);
        let (step, about) = match deal {
            StashDeal::Apply => (
                StashStep::Apply { id, drops: false },
                format!("Applied {name}, which stays in the stash"),
            ),
            StashDeal::Pop => {
                (StashStep::Apply { id, drops: true }, format!("Applied {name} and removed it"))
            }
            StashDeal::Drop => {
                (StashStep::Drop { id }, format!("Dropped {name}. C-/ brings it back"))
            }
        };
        let step = LocalStep { folder, step: GitStep::Stash(step), about };
        if deal == StashDeal::Drop {
            let label = format!("Drop {name} {}? (y/n) ", plain_name(&title));
            self.ask(label, Purpose::Git(GitQuestion::Local(step)));
            return Vec::new();
        }
        self.start_when_saved("Apply the stash", step)
    }

    /// Moves the changes into the stash with the message from the prompt.
    pub(in crate::editor) fn save_in_stash(&mut self, own: Stashing, input: &str) -> Vec<Effect> {
        let Stashing::Save { folder, with_untracked } = own else { return Vec::new() };
        let step = StashStep::Save { message: input.trim().into(), with_untracked };
        let about = "The changes are in the stash. z p brings them back".into();
        let step = LocalStep { folder, step: GitStep::Stash(step), about };
        self.start_when_saved("Stash the changes", step)
    }

    pub(super) fn finish_stash_step(&mut self, own: LocalStep, done: Stashed) {
        let LocalStep { folder, about, .. } = own;
        self.message = about;
        let (step, about) = match done {
            Stashed::Nothing => {
                self.message = "Git has found nothing for the stash".into();
                return;
            }
            Stashed::Conflicts { paths } => {
                self.git_view.undo = None;
                let names = named(paths.iter().map(|path| plain_name(path)));
                self.message = format!(
                    "The stash has conflicts in {names}. Solve and stage them. The stash stays"
                );
                return;
            }
            Stashed::Applied | Stashed::Restored => {
                self.git_view.undo = None;
                return;
            }
            Stashed::Saved(Stash { id, .. }) => {
                (StashStep::Apply { id, drops: true }, "Brought the changes back".into())
            }
            Stashed::Dropped(own) => {
                let about = format!("Brought back {}", plain_name(&own.title));
                (StashStep::Restore(own), about)
            }
        };
        let step = LocalStep { folder, step: GitStep::Stash(step), about };
        self.git_view.undo = Some(Undo::Step(step));
    }
}
