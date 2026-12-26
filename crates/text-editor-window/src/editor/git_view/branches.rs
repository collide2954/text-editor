//! The branches in the `*git*` buffer. A prompt with a list comes first, and a new name after it.

use text_editor_interface::text::plain_name;
use text_editor_protocol::{
    Answer, Branch, Branched, Branches, Call, Commit, GitStep, Problem, Start, Switch,
};

use super::step::LocalStep;
use super::undo::Undo;
use super::{GitCall, GitQuestion, many, named};
use crate::editor::prompts::{Prompt, Purpose};
use crate::editor::{Editor, Effect, Waiting, explain};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchDeal {
    Switch,
    Create { switches: bool },
    Rename,
    Delete,
}

/// The branches for a prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branching {
    pub deal: BranchDeal,
    folder: String,
    branches: Box<Branches>,
    /// The commit at the cursor, where a new branch can start.
    here: Option<Listed>,
    /// The branch that the user has chosen. The prompt is then for the new name.
    chosen: Option<Listed>,
}

/// A branch in the list of a prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub upstream: String,
    pub title: String,
    commit: String,
    start: Start,
}

impl Listed {
    fn new(own: &Branch) -> Self {
        let name = own.name.clone();
        let start = match own.server {
            Some(_) => Start::Remote { name, follows: false },
            None => Start::Branch(name),
        };
        Self {
            name: own.name.clone(),
            upstream: own.upstream.clone().unwrap_or_default(),
            title: own.title.clone(),
            commit: own.commit.clone(),
            start,
        }
    }

    /// A commit in a list, by its abbreviated hash.
    fn of_commit(own: &Commit) -> Self {
        Self {
            name: own.short.clone(),
            upstream: String::new(),
            title: plain_name(&own.title),
            commit: own.id.clone(),
            start: Start::Commit(own.id.clone()),
        }
    }

    /// The current commit without a branch.
    fn of_head(commit: &str) -> Self {
        Self {
            name: "HEAD".into(),
            upstream: String::new(),
            title: "The commit that is checked out".into(),
            commit: commit.into(),
            start: Start::Commit(commit.into()),
        }
    }
}

impl Branching {
    /// Returns the branches that the prompt offers, with the most probable one first.
    pub fn list(&self) -> Vec<Listed> {
        if self.chosen.is_some() {
            return Vec::new();
        }
        let Branches { current, commit, list } = &*self.branches;
        let is_current = |own: &Branch| own.server.is_none() && Some(&own.name) == current.as_ref();
        let is_local = |name: &str| list.iter().any(|own| own.server.is_none() && own.name == name);
        let is_offered = |own: &&Branch| match (self.deal, &own.server) {
            (BranchDeal::Switch, Some(server)) => !is_local(&server.branch),
            (BranchDeal::Switch | BranchDeal::Delete, None) => !is_current(own),
            (BranchDeal::Rename | BranchDeal::Delete, Some(_)) => false,
            _ => true,
        };
        let mut offered: Vec<_> = list.iter().filter(is_offered).collect();
        offered.sort_by_key(|own| !is_current(own));
        let head = commit.as_ref().filter(|_| {
            matches!(self.deal, BranchDeal::Create { .. }) && !list.iter().any(is_current)
        });
        let head = head.map(|commit| Listed::of_head(commit));
        let first = self.here.clone().into_iter().chain(head);
        first.chain(offered.into_iter().map(Listed::new)).collect()
    }

    /// Returns the branches whose names match an input, each with its place in the list. The name that
    /// is the input comes first.
    pub fn matches(&self, input: &str) -> Vec<(usize, Listed)> {
        let mut list: Vec<_> = self.list().into_iter().enumerate().collect();
        let words = input.to_lowercase();
        list.retain(|(_, own)| {
            let name = own.name.to_lowercase();
            words.split_whitespace().all(|word| name.contains(word))
        });
        list.sort_by_key(|(_, own)| (own.name != input, !own.name.starts_with(input)));
        list
    }

    /// Whether the prompt accepts only a branch in the list.
    pub const fn needs_choice(&self) -> bool {
        self.chosen.is_none()
    }

    /// Returns the prompt with the list, or the reason why there is none.
    fn question(self) -> Result<Prompt, String> {
        let current = self.branches.current.as_deref().unwrap_or_default();
        if self.list().is_empty() {
            return Err(match self.deal {
                _ if self.branches.commit.is_none() => {
                    format!("{current} does not have a commit yet")
                }
                BranchDeal::Rename => "There is no branch".into(),
                _ => "There is no other branch. b c creates one".into(),
            });
        }
        let (label, shows_list) = match self.deal {
            BranchDeal::Switch => ("Switch to: ", true),
            BranchDeal::Create { .. } => ("Start the new branch at: ", false),
            BranchDeal::Rename => ("Rename the branch: ", false),
            BranchDeal::Delete => ("Delete the branch: ", true),
        };
        let prompt = Prompt::new(label.into(), String::new(), Purpose::Branch(self));
        Ok(if shows_list { prompt.with_pane() } else { prompt })
    }

    fn step(&self, step: GitStep, about: String) -> LocalStep {
        LocalStep { folder: self.folder.clone(), step, about }
    }

    /// Returns the switch to a branch in the list. For one on a server, this creates a local branch
    /// that follows it.
    fn switch(&self, listed: Listed) -> LocalStep {
        let server = self.branches.list.iter().find(|own| own.name == listed.name);
        let server = server.and_then(|own| own.server.as_ref());
        let (to, start) = match (listed.start, server) {
            (Start::Remote { name, .. }, Some(server)) => {
                (server.branch.clone(), Some(Start::Remote { name, follows: true }))
            }
            _ => (listed.name, None),
        };
        let mut about = format!("Switched to {to}");
        if let Branches { current: None, commit: Some(commit), .. } = &*self.branches {
            // No branch has this commit, so only the message still names it.
            about = format!("{about} from {}", &commit[..commit.len().min(7)]);
        }
        self.step(GitStep::Switch(Switch { to, start, stashes: false }), about)
    }
}

impl Editor {
    /// Reads the branches for a prompt.
    pub(super) fn ask_for_branch(&mut self, deal: BranchDeal) -> Vec<Effect> {
        let Some(folder) = self.file().git.as_ref().map(|git| git.folder().to_owned()) else {
            return Vec::new();
        };
        let here = self.commit_here().filter(|_| matches!(deal, BranchDeal::Create { .. }));
        let here = here.map(Listed::of_commit);
        self.ask_options_later("Branch: ".into(), self.next_call);
        let waiting = Waiting::Git(GitCall::Branches { deal, folder: folder.clone(), here });
        vec![self.send(Call::Git { folder, step: GitStep::Branches }, waiting)]
    }

    pub(super) fn receive_branches(
        &mut self,
        call: u64,
        (deal, folder, here): (BranchDeal, String, Option<Listed>),
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let Some(keys) = self.take_early_keys(call) else { return Vec::new() };
        let question = match result {
            Ok(Answer::Branches(branches)) => {
                Branching { deal, folder, branches, here, chosen: None }.question()
            }
            Ok(_) => return Vec::new(),
            Err(problem) => Err(explain(&problem)),
        };
        self.open_question(question);
        self.press_early_keys(keys)
    }

    /// Takes the next step after the choice of a branch, which is a question for some acts.
    pub(in crate::editor) fn choose_branch(&mut self, own: Branching, index: usize) -> Vec<Effect> {
        let Some(listed) = own.list().into_iter().nth(index) else { return Vec::new() };
        let is_same = own.branches.commit.as_ref() == Some(&listed.commit);
        match own.deal {
            BranchDeal::Switch => {
                let step = own.switch(listed);
                if is_same {
                    self.start_local_step(step)
                } else {
                    self.start_when_saved("Switch", step)
                }
            }
            BranchDeal::Delete => {
                let Listed { name, commit, .. } = listed;
                let about = format!("Deleted {name}. C-/ brings it back");
                let step = GitStep::DeleteBranch { name, commit, is_sure: false };
                self.start_local_step(own.step(step, about))
            }
            BranchDeal::Create { .. } | BranchDeal::Rename => {
                let is_renamed = own.deal == BranchDeal::Rename;
                let label = if is_renamed {
                    format!("Rename {} to: ", listed.name)
                } else {
                    format!("New branch from {}: ", listed.name)
                };
                let input = if is_renamed { listed.name.clone() } else { String::new() };
                let own = Branching { chosen: Some(listed), ..own };
                self.prompt = Some(Prompt::new(label, input, Purpose::Branch(own)));
                Vec::new()
            }
        }
    }

    /// Creates or renames a branch with the name from the prompt.
    pub(in crate::editor) fn name_branch(&mut self, own: &Branching, input: &str) -> Vec<Effect> {
        let Some(listed) = own.chosen.clone() else { return Vec::new() };
        let name = input.trim().to_owned();
        let is_same = own.branches.commit.as_ref() == Some(&listed.commit);
        match own.deal {
            BranchDeal::Rename if name == listed.name => Vec::new(),
            BranchDeal::Rename => {
                let about = format!("Renamed {} to {name}", listed.name);
                let step = GitStep::RenameBranch { from: listed.name, to: name };
                self.start_local_step(own.step(step, about))
            }
            BranchDeal::Create { switches: false } => {
                let about = format!("Created {name}");
                let step = GitStep::CreateBranch { name, start: listed.start };
                self.start_local_step(own.step(step, about))
            }
            _ => {
                let about = format!("Created {name} and switched to it");
                let switch = Switch { to: name, start: Some(listed.start), stashes: false };
                let step = own.step(GitStep::Switch(switch), about);
                if is_same {
                    self.start_local_step(step)
                } else {
                    self.start_when_saved("Switch", step)
                }
            }
        }
    }

    pub(super) fn finish_branch_step(&mut self, own: LocalStep, done: Branched) {
        let LocalStep { folder, step, about } = own;
        let (label, step) = match (done, step) {
            (Branched::Deleted(deleted), _) => {
                self.message = about;
                let about = format!("Brought back {}", deleted.name);
                let step = GitStep::RestoreBranch(deleted);
                self.git_view.undo = Some(Undo::Step(LocalStep { folder, step, about }));
                return;
            }
            (Branched::InWay { paths }, GitStep::Switch(own)) => {
                let names = named(paths.iter().map(|path| plain_name(path)));
                let label = format!(
                    "Your changes in {names} cannot move to {}. Stash them and switch? (y/n) ",
                    own.to
                );
                (label, GitStep::Switch(Switch { stashes: true, ..own }))
            }
            (Branched::OnlyHere { commits }, GitStep::DeleteBranch { name, commit, .. }) => {
                let count = many(commits, "commit");
                let label =
                    format!("{name} has {count} that no other branch has. Delete it? (y/n) ");
                (label, GitStep::DeleteBranch { name, commit, is_sure: true })
            }
            (done, _) => {
                self.git_view.undo = None;
                self.message = about;
                if done == (Branched::Switched { is_stashed: true }) {
                    self.message.push_str(". Your changes are in the stash, and z p applies them");
                }
                return;
            }
        };
        let own = GitQuestion::Local(LocalStep { folder, step, about });
        // The user can be in another prompt by now.
        self.questions.push_back(Prompt::new(label, String::new(), Purpose::Git(own)));
        self.ask_next();
    }
}
