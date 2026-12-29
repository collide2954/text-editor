//! Push, fetch and pull. A question comes first, and one of its answers starts the step.

use text_editor_interface::text::plain_name;
use text_editor_protocol::{
    Answer, Call, Combination, Combine, Combined, GitStep, Problem, Push, RemoteBranch, Remotes,
    StepKind, Target, can_force,
};

use super::stopped::about_conflicts;
use super::{GitAct, GitCall, GitQuestion, many, named, offer};
use crate::documentation::Documentation;
use crate::editor::options::Pick;
use crate::editor::prompts::{Prompt, Purpose};
use crate::editor::questions::Blocked;
use crate::editor::reading::Cover;
use crate::editor::{Editor, Effect, Waiting, explain};
use crate::file::File;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deal {
    Push,
    Fetch,
    Pull,
}

/// A step that talks to a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerStep {
    folder: String,
    step: GitStep,
    /// The combination after a pull. The hash of the last new commit is not known before.
    then: Option<Combination>,
}

/// A step that is running.
#[derive(Clone, Debug)]
pub struct Running {
    call: u64,
    /// The words for the mode line, such as `pushing to origin/main`.
    text: String,
    is_push: bool,
}

/// The commits that another branch adds to the current one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joining {
    folder: String,
    own: Combination,
}

/// The branches and the remotes for the questions of a push, a fetch or a pull.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choosing {
    pub deal: Deal,
    folder: String,
    remotes: Box<Remotes>,
}

impl ServerStep {
    /// Describes the step while it runs.
    fn text(&self) -> String {
        match &self.step {
            GitStep::Push(push) => format!("pushing to {}", push.to),
            GitStep::Fetch { remote: Some(remote) } => format!("fetching from {remote}"),
            GitStep::FetchBranch(from) => format!("pulling from {from}"),
            _ => "fetching from all remotes".into(),
        }
    }
}

impl Choosing {
    /// Returns the branches or the remotes that match an input.
    pub fn names(&self, input: &str) -> Vec<String> {
        let mut names: Vec<_> = match self.deal {
            Deal::Fetch => self.remotes.names.clone(),
            Deal::Push | Deal::Pull => {
                self.remotes.branches.iter().map(ToString::to_string).collect()
            }
        };
        let input = input.to_lowercase();
        names.retain(|name| {
            let name = name.to_lowercase();
            input.split_whitespace().all(|word| name.contains(word))
        });
        names
    }

    /// Reads a name such as `origin/main`. The name of a remote can also contain a slash.
    fn branch(&self, name: &str) -> Result<RemoteBranch, String> {
        let own = self.remotes.names.iter().filter_map(|remote| {
            let branch = name.strip_prefix(remote.as_str())?.strip_prefix('/')?;
            Some(RemoteBranch { remote: remote.clone(), branch: branch.trim().into() })
        });
        let own = own.filter(|own| !own.branch.is_empty()).max_by_key(|own| own.remote.len());
        own.ok_or_else(|| {
            let first = self.remotes.names.first().map_or("origin", |name| name);
            format!("Write the remote and the branch, such as {first}/main")
        })
    }

    fn server(&self, step: GitStep) -> ServerStep {
        ServerStep { folder: self.folder.clone(), step, then: None }
    }

    /// Returns the push to a branch. Without an upstream, the current branch follows it from then on.
    fn push(&self, to: &RemoteBranch) -> ServerStep {
        let Remotes { branch, commit, upstream, .. } = &*self.remotes;
        self.server(GitStep::Push(Push {
            branch: branch.clone().unwrap_or_default(),
            commit: commit.clone().unwrap_or_default(),
            to: to.clone(),
            sets_upstream: upstream.is_none(),
            replaces: None,
        }))
    }

    fn pull(&self, from: &RemoteBranch) -> ServerStep {
        let then = Combination {
            branch: self.remotes.branch.clone().unwrap_or_default(),
            commit: self.remotes.commit.clone(),
            from: from.to_string(),
            other: String::new(),
            how: None,
        };
        ServerStep { then: Some(then), ..self.server(GitStep::FetchBranch(from.clone())) }
    }

    /// Returns the prompt for another branch or another remote.
    fn elsewhere(self) -> Prompt {
        let Remotes { branch, push, upstream, .. } = &*self.remotes;
        let branch = branch.as_deref().unwrap_or_default();
        let label = match self.deal {
            Deal::Push => format!("Push {branch} to: "),
            Deal::Fetch => "Fetch from: ".into(),
            Deal::Pull => format!("Pull into {branch} from: "),
        };
        // Without an upstream, the branch with the same name is the usual one.
        let is_first = upstream.is_none() && self.deal != Deal::Fetch;
        let name = push.as_ref().filter(|_| is_first).map(|push| push.name.to_string());
        Prompt::new(label, name.unwrap_or_default(), Purpose::Elsewhere(self))
    }

    /// Returns the question before the step, or the reason why there is none.
    fn question(self) -> Result<Prompt, String> {
        let Remotes { branch, commit, names, upstream, push, .. } = &*self.remotes;
        let Some(first) = names.first() else {
            return Err("This repository is without a remote. \"git remote add\" adds one".into());
        };
        if self.deal == Deal::Fetch {
            let own = upstream.as_ref().map_or(first, |upstream| &upstream.name.remote);
            let fetch = |remote| GitQuestion::Server(self.server(GitStep::Fetch { remote }));
            let mut offers = vec![
                offer('u', own, "Gets the new commits of this remote.", fetch(Some(own.clone()))),
                offer('a', "all remotes", "Gets the new commits of each remote.", fetch(None)),
            ];
            if names.len() > 1 {
                let act = GitQuestion::Elsewhere(self.clone());
                offers.push(offer('e', "another one", "Opens a prompt for the remote.", act));
            }
            return Ok(Editor::with_options("Fetch from", offers));
        }
        let Some(branch) = branch else {
            return Err("No branch is checked out, so there is none to push or to pull into".into());
        };
        let is_push = self.deal == Deal::Push;
        if is_push && commit.is_none() {
            return Err(format!("{branch} does not have a commit yet"));
        }
        let offered = |letter, target: &Target| {
            let act = if is_push { self.push(&target.name) } else { self.pull(&target.name) };
            let help = if is_push { about_push(target) } else { about_pull(target) };
            offer(letter, &target.name.to_string(), &help, GitQuestion::Server(act))
        };
        // The user can only create the branch, which needs its name.
        let is_known = |push: &&Target| push.commit.is_some() || (is_push && upstream.is_some());
        let own = push.as_ref().filter(is_known).map(|push| offered('p', push));
        let mut offers: Vec<_> = own.into_iter().collect();
        offers.extend(upstream.as_ref().map(|upstream| offered('u', upstream)));
        if offers.is_empty() {
            return Ok(self.elsewhere());
        }
        let act = GitQuestion::Elsewhere(self.clone());
        offers.push(offer(
            'e',
            "another branch",
            "Opens a prompt for the remote and the branch.",
            act,
        ));
        if is_push {
            let help = "Replaces the commits on the server, after a question.";
            let own = offer('f', "with force", help, GitQuestion::Force(self.clone()));
            offers.push(match self.clone().force() {
                Ok(_) => own,
                Err(reason) => Pick { help: format!("{reason}."), applies: false, ..own },
            });
        }
        let start = if is_push { format!("Push {branch} to") } else { "Pull from".into() };
        Ok(Editor::with_options(&start, offers))
    }

    /// Returns the question before a push with force, or the reason why there is none.
    fn force(self) -> Result<Prompt, String> {
        let Remotes { push, upstream, branch, .. } = &*self.remotes;
        let known = push.iter().chain(upstream).filter(|target| target.commit.is_some());
        let known: Vec<_> = known.collect();
        let free: Vec<_> =
            known.iter().filter(|target| can_force(&target.name.branch)).copied().collect();
        if let Some(main) = known.first().filter(|_| free.is_empty()) {
            return Err(format!("{} never gets a push with force", main.name));
        }
        let others = |target: &Target| target.distance.map_or(0, |(_, others)| others);
        let behind = free.into_iter().filter(|target| others(target) > 0);
        let questions = behind.map(|target| {
            let mut own = self.push(&target.name);
            if let GitStep::Push(push) = &mut own.step {
                push.replaces.clone_from(&target.commit);
            }
            let (name, count) = (&target.name, many(others(target), "commit"));
            let branch = branch.as_deref().unwrap_or_default();
            let label =
                format!("Push {branch} to {name} with force? This removes {count} there (y/n) ");
            (name.to_string(), count, label, own)
        });
        let mut questions: Vec<_> = questions.collect();
        match questions.len() {
            0 => Err("No commit is in the way, so a push without force is enough".into()),
            1 => {
                let (_, _, label, own) = questions.remove(0);
                let purpose = Purpose::Git(GitQuestion::Server(own));
                Ok(Prompt::new(label, String::new(), purpose))
            }
            _ => {
                let offers = questions.into_iter().zip(['p', 'u']).map(|(own, letter)| {
                    let (name, count, label, own) = own;
                    let help = format!("Removes {count} there. It asks first.");
                    offer(letter, &name, &help, GitQuestion::ForceTo { label, own })
                });
                Ok(Editor::with_options("Push with force to", offers.collect()))
            }
        }
    }
}

/// Describes what a push sends to a branch.
fn about_push(target: &Target) -> String {
    match target.distance {
        _ if target.commit.is_none() => "Creates this branch.".into(),
        Some((0, 0)) => "Has all commits already.".into(),
        Some((own, 0)) => format!("Sends {}.", many(own, "commit")),
        Some((_, others)) => {
            format!("Has {} that a pull has to get first.", many(others, "other commit"))
        }
        None => String::new(),
    }
}

/// Describes what the last fetch has found on a branch.
fn about_pull(target: &Target) -> String {
    match target.distance {
        Some((_, others @ 1..)) => format!("Has {}.", many(others, "new commit")),
        _ => "Had no new commit at the last fetch.".into(),
    }
}

/// Returns the message after a rebase. `start` is about the commits from the server.
fn about_rebase(start: &str, own: u64, left_out: u64) -> String {
    let moved = format!("moved your {} after them", many(own, "commit"));
    let gone = "whose changes the server already has";
    match (own, left_out) {
        (_, 0) => format!("{start}, and {moved}"),
        (0, _) => format!("{start}, and left out your {}, {gone}", many(left_out, "commit")),
        _ => format!("{start}, {moved} and left out {left_out}, {gone}"),
    }
}

impl Editor {
    /// Opens the question about the destination of a push, or the source of a fetch or a pull.
    pub(super) fn ask_for_server(&mut self, deal: Deal) -> Vec<Effect> {
        let folder = self.status().map(|status| status.repository().folder.clone());
        let Some(folder) = folder else { return Vec::new() };
        if self.is_step_running() {
            return Vec::new();
        }
        let label = match deal {
            Deal::Push => "Push ",
            Deal::Fetch => "Fetch ",
            Deal::Pull => "Pull ",
        };
        self.ask_options_later(label.into(), self.next_call);
        let waiting = Waiting::Git(GitCall::Remotes { deal, folder: folder.clone() });
        vec![self.send(Call::Git { folder, step: GitStep::Remotes }, waiting)]
    }

    /// Shows a message about a running step, because only one can run at a time.
    fn is_step_running(&mut self) -> bool {
        let Some(Running { text, .. }) = &self.git_view.running else { return false };
        self.message = format!("Git is still {text}. C-c C-k in *git* stops it");
        true
    }

    pub(super) fn receive_remotes(
        &mut self,
        call: u64,
        (deal, folder): (Deal, String),
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let Some(keys) = self.take_early_keys(call) else { return Vec::new() };
        let question = match result {
            Ok(Answer::Remotes(remotes)) => Choosing { deal, folder, remotes }.question(),
            Ok(_) => return Vec::new(),
            Err(problem) => Err(explain(&problem)),
        };
        self.open_question(question);
        self.press_early_keys(keys)
    }

    pub(super) fn open_question(&mut self, question: Result<Prompt, String>) {
        match question {
            Ok(prompt) => self.prompt = Some(prompt),
            Err(reason) => self.message = reason,
        }
    }

    pub(super) fn ask_elsewhere(&mut self, own: Choosing) {
        self.prompt = Some(own.elsewhere());
    }

    pub(super) fn ask_for_force(&mut self, own: Choosing) {
        self.open_question(own.force());
    }

    /// Runs the step with the name from the prompt for another branch or another remote.
    pub(in crate::editor) fn go_elsewhere(&mut self, own: &Choosing, name: &str) -> Vec<Effect> {
        let step = match own.deal {
            Deal::Push => own.branch(name).map(|branch| own.push(&branch)),
            Deal::Pull => own.branch(name).map(|branch| own.pull(&branch)),
            Deal::Fetch if own.remotes.names.iter().any(|own| own == name) => {
                Ok(own.server(GitStep::Fetch { remote: Some(name.into()) }))
            }
            Deal::Fetch => Err(format!("There is no remote {name}")),
        };
        match step {
            Ok(step) => self.start_step(step),
            Err(reason) => {
                self.message = reason;
                Vec::new()
            }
        }
    }

    pub(super) fn start_step(&mut self, own: ServerStep) -> Vec<Effect> {
        if self.is_step_running() {
            return Vec::new();
        }
        // The output of an older step would look like the one of this step.
        let is_old = self.covers.help.as_ref().is_some_and(Documentation::is_of_git);
        if is_old && self.cover == Some(Cover::Help) && !self.in_pane {
            self.close_documentation();
        }
        let text = own.text();
        self.message = format!("{}{}. C-c C-k stops it", text[..1].to_uppercase(), &text[1..]);
        let is_push = matches!(own.step, GitStep::Push(_));
        self.set_running(Some(Running { call: self.next_call, text, is_push }));
        let call = Call::Git { folder: own.folder.clone(), step: own.step.clone() };
        vec![self.send(call, Waiting::Git(GitCall::Server(own)))]
    }

    /// Notes the running step, which the mode line of `*git*` shows.
    fn set_running(&mut self, running: Option<Running>) {
        let text = running.as_ref().map(|running| running.text.clone());
        self.git_view.running = running;
        if let Some(status) = self.files.iter_mut().find_map(File::status_mut) {
            status.running = text;
        }
    }

    pub(super) fn stop_step(&mut self) -> Vec<Effect> {
        let Some(running) = &self.git_view.running else {
            self.message = "Git is not talking to a server".into();
            return Vec::new();
        };
        let call = running.call;
        self.message = "Stopping Git".into();
        vec![self.send(Call::StopGit { call }, Waiting::Nothing)]
    }

    /// Forgets the running step, because the host has ended.
    pub(in crate::editor) fn lose_step(&mut self) {
        self.git_view.after_saves = None;
        self.set_running(None);
    }

    /// Returns the reason to ask before the window closes. A stopped fetch changes nothing.
    pub(in crate::editor) fn running_push(&self) -> Option<String> {
        let running = self.git_view.running.as_ref().filter(|running| running.is_push)?;
        Some(format!("Git is still {}", running.text))
    }

    pub(super) fn receive_step(
        &mut self,
        own: ServerStep,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        self.set_running(None);
        // The message about the start would hide the question of trust.
        self.message.clear();
        match result {
            Ok(Answer::Pushed { is_same, output }) => {
                let GitStep::Push(push) = &own.step else { return Vec::new() };
                self.message = if is_same {
                    format!("{} has all commits already", push.to)
                } else {
                    format!("Pushed {} to {}", push.branch, push.to)
                };
                let has_answer = output.lines().any(|line| {
                    line.strip_prefix("remote:").is_some_and(|text| !text.trim().is_empty())
                });
                if has_answer {
                    self.message.push_str(". $ shows the answer of the server");
                }
                self.git_view.output = Some(output);
            }
            Ok(Answer::Fetched { changed, commit, output }) => {
                self.git_view.output = Some(output);
                if let Some((then, other)) = own.then.zip(commit) {
                    let joining = Combination { other, ..then };
                    return self.join(Joining { folder: own.folder, own: joining });
                }
                self.message = if changed.is_empty() {
                    "Fetched, and nothing is new".into()
                } else {
                    let names = named(changed.iter().map(|name| plain_name(name)));
                    format!("Fetched the new commits of {names}")
                };
            }
            Ok(_) => {}
            Err(Problem::Stopped) if matches!(own.step, GitStep::Push(_)) => {
                self.message = "Stopped. A fetch shows if the commits have arrived".into();
            }
            Err(Problem::Outdated) => {
                self.message = "The branch is different now. Nothing was pushed, look again".into();
            }
            Err(problem) => self.receive_failure(problem, GitAct::Server(own)),
        }
        self.refresh_status()
    }

    /// Adds the commits of another branch to the current one.
    pub(super) fn join(&mut self, joining: Joining) -> Vec<Effect> {
        let Joining { folder, own } = joining.clone();
        self.message = format!("Combining {} with {}", own.branch, own.from);
        let call = Call::Git { folder, step: GitStep::Combine(own) };
        vec![self.send(call, Waiting::Git(GitCall::Join(joining)))]
    }

    pub(super) fn receive_joined(
        &mut self,
        joining: Joining,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let Combination { branch, from, .. } = &joining.own;
        self.message.clear();
        match result {
            Ok(Answer::Combined(combined)) => {
                self.git_view.undo = None;
                self.message = match combined {
                    Combined::Nothing => format!("{branch} has all commits of {from} already"),
                    Combined::Forward { commits } => {
                        format!("Pulled {} from {from}", many(commits, "commit"))
                    }
                    Combined::Merged { commits } => {
                        format!("Merged {} from {from}", many(commits, "commit"))
                    }
                    Combined::Rebased { own, left_out, commits } => {
                        let start = format!("Pulled {} from {from}", many(commits, "commit"));
                        about_rebase(&start, own, left_out)
                    }
                    Combined::Conflicts { how, paths } => {
                        let kind = match how {
                            Combine::Merge => StepKind::Merge,
                            Combine::Rebase => StepKind::Rebase,
                        };
                        about_conflicts(kind, &paths)
                    }
                    Combined::Undecided { own, commits } => {
                        self.ask_how(&joining, own, commits);
                        return self.refresh_status();
                    }
                };
            }
            Ok(_) => {}
            Err(Problem::Outdated) => {
                self.message = "The branch is different now. It stays as it is, pull again".into();
            }
            Err(problem) => self.receive_failure(problem, GitAct::Join(joining)),
        }
        self.refresh_status()
    }

    /// Opens the question how to combine two branches that both have new commits.
    fn ask_how(&mut self, joining: &Joining, own: u64, commits: u64) {
        let act = |how| {
            let own = Combination { how: Some(how), ..joining.own.clone() };
            GitQuestion::Join(Joining { own, ..joining.clone() })
        };
        let start = format!(
            "{} has {} and {} has {}. Combine them with",
            joining.own.branch,
            many(own, "own commit"),
            joining.own.from,
            many(commits, "other")
        );
        let moves = "Moves your commits after the other ones, which changes their hashes.";
        let offers = vec![
            offer('m', "a merge", "Makes a commit with both sides.", act(Combine::Merge)),
            offer('r', "a rebase", moves, act(Combine::Rebase)),
        ];
        // The user can be in another prompt by now.
        self.questions.push_back(Self::with_options(&start, offers));
        self.ask_next();
    }

    /// Shows why a step has failed. If one line does not say it, the output opens below.
    pub(super) fn receive_failure(&mut self, problem: Problem, act: GitAct) {
        let Problem::GitFailed { reason, output, is_clear } = problem else {
            return self.receive_refusal(problem, Blocked::Git(Box::new(act)));
        };
        let opens = !is_clear && output.trim().lines().count() > 1;
        (self.message, self.git_view.output) = (reason, Some(output));
        if opens && !self.in_pane {
            self.read_output();
            self.in_pane = false;
        }
    }

    /// Opens what Git and the server have written in the last step with a server.
    pub(super) fn read_output(&mut self) {
        let output = self.git_view.output.as_deref().map(str::trim).filter(|own| !own.is_empty());
        let Some(output) = output else {
            self.message = "Git has written nothing".into();
            return;
        };
        self.covers.help = Some(Documentation::of_git(output));
        self.read_in(Cover::Help);
    }
}
