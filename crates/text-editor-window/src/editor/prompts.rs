use std::collections::HashMap;

use text_editor_interface::text::plain_name;
use text_editor_interface::{Answer, Form, QuestionId};
use text_editor_plugin::{CodeCommand, is_id};
use text_editor_protocol::{Action, ActionId, ActionKind, FileId, Spot};
use text_editor_text::{Document, Selection, Selections, Text, joined};

use super::choices::Choices;
use super::environments::{Found, Offer};
use super::files::Buffer;
use super::git_view::{Branching, Choosing, Deal, GitQuestion, Listed, Stashing};
use super::letters::Targets;
use super::names::Names;
use super::options::{Options, Pick};
use super::outcomes::Outcome;
use super::places::{Place, Places};
use super::project_files::Finder;
use super::project_search::Probe;
use super::replace::Replacing;
use super::search::Search;
use super::symbols::Query;
use super::themes::PLAIN;
use super::work::{Kind, Task};
use super::{CANCEL, Editor, Effect, Here, shown};
use crate::command::{
    Command, DEFAULT_KEYS, GIT_MESSAGE_KEYS, GIT_STATUS_KEYS, LISTING_KEYS, PLUGIN_LIST_KEYS,
    RESULT_KEYS, TERMINAL_KEYS,
};
use crate::diff::{DiffKind, DiffLine};
use crate::documentation::{Documentation, DocumentationPane};
use crate::key::{Key, Name};
use crate::mode::{self, ModeLine};
use crate::panes::Extent;
use crate::path;
use crate::plugins::PluginFile;
use crate::screen::{Hint, Pane, Row, cut, length};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    OpenFile,
    OpenInProject(Box<Finder>),
    SearchProject(Box<Probe>),
    ListFolder,
    SwitchFile,
    RunCommand,
    Commit {
        file: Option<FileId>,
    },
    Rename {
        here: Here,
        old: String,
    },
    Act {
        here: Here,
        actions: Vec<Action>,
        /// The changes of each action that has been selected.
        outcomes: Vec<(ActionId, Outcome)>,
    },
    /// `found` is empty until the response of the host. The user can type a folder before that.
    SelectEnvironment {
        file: FileId,
        found: Found,
    },
    Visit(Places),
    InstallPlugin,
    RestorePlugin,
    RemovePlugin,
    ConfirmRemoval {
        id: String,
    },
    LoadPlugin,
    Overwrite {
        file: FileId,
    },
    /// Discards the unsaved changes of a file and loads it from the disk.
    Revert {
        file: FileId,
    },
    /// The new path of a file, or of `*scratch*` without an ID.
    SaveAs {
        file: Option<FileId>,
    },
    /// Overwrites another file with `save-as`. `path` is `None` until the host responds, and until
    /// then no answer is accepted.
    OverwriteOther {
        file: Option<FileId>,
        path: Option<String>,
    },
    CloseChanged {
        file: Option<FileId>,
    },
    /// `program` is `None` until the host responds, and until then no answer is accepted.
    EndTerminal {
        program: Option<String>,
    },
    QuitAnyway,
    /// Quits although a plugin has unfinished work.
    QuitWithPlugins,
    /// Closes the current file although a plugin runs its code.
    StopCode,
    /// `program` is `None` until the host responds, as in `EndTerminal`.
    QuitWithProgram {
        program: Option<String>,
    },
    /// The destination of a copy or a move.
    Target {
        kind: Kind,
        paths: Vec<String>,
    },
    MakeFolder,
    SelectTheme,
    SelectKeys,
    TrustFolder,
    /// A line in a file, or in a document without an ID, such as a listing or the one in the pane.
    Line {
        file: Option<FileId>,
    },
    Search(Box<Search>),
    /// The new text for the matches of a search.
    Replace(Box<Replacing>),
    Letters(Targets),
    /// `task` is `None` until the host sends the plan, and until then `y` is ignored.
    Work {
        task: Option<Task>,
    },
    TakeBack {
        work: u64,
    },
    /// A question of a plugin.
    Plugin {
        plugin: String,
        question: QuestionId,
        form: Form,
    },
    /// A question of a plugin with choices.
    Choose(Choices),
    SelectModeLine,
    Git(GitQuestion),
    Options(Options),
    /// The branch or the remote of a push, a fetch or a pull.
    Elsewhere(Choosing),
    Branch(Branching),
    Stash(Stashing),
}

impl Purpose {
    /// Returns the plugin that has asked, and the ID of the question.
    pub(super) const fn of_plugin(&self) -> Option<(&String, QuestionId)> {
        match self {
            Self::Plugin { plugin, question, .. }
            | Self::Choose(Choices { plugin, question, .. }) => Some((plugin, *question)),
            _ => None,
        }
    }

    const fn is_question(&self) -> bool {
        matches!(
            self,
            Self::Overwrite { .. }
                | Self::OverwriteOther { .. }
                | Self::Revert { .. }
                | Self::CloseChanged { .. }
                | Self::EndTerminal { .. }
                | Self::QuitAnyway
                | Self::QuitWithPlugins
                | Self::StopCode
                | Self::QuitWithProgram { .. }
                | Self::Work { .. }
                | Self::TakeBack { .. }
                | Self::ConfirmRemoval { .. }
                | Self::Git(_)
                | Self::Options(_)
                | Self::Plugin { form: Form::Confirmation, .. }
        )
    }

    /// Whether this is a question that the host has yet to complete.
    pub(super) const fn waits(&self) -> bool {
        matches!(
            self,
            Self::OverwriteOther { path: None, .. }
                | Self::EndTerminal { program: None }
                | Self::Work { task: None }
                | Self::Options(Options::Waiting { .. })
        )
    }
}

/// A prompt in the minibuffer with its input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub label: String,
    pub input: String,
    /// The number of characters after the cursor, which is 0 at the end of the input.
    after: usize,
    pub(super) purpose: Purpose,
    /// The index of the completion that `RET` accepts.
    chosen: usize,
    /// The first visible row of the `*Completions*` pane, if it is open.
    top: Option<usize>,
    /// The names that complete a path.
    pub(super) names: Option<Names>,
    /// The input before a selected name replaced its end.
    typed: Option<String>,
    /// The place of the input in the earlier texts, counted from 1 at the last one, or 0 for a new one.
    recalled: usize,
}

impl Prompt {
    pub(super) const fn new(label: String, input: String, purpose: Purpose) -> Self {
        Self {
            label,
            input,
            after: 0,
            purpose,
            chosen: 0,
            top: None,
            names: None,
            typed: None,
            recalled: 0,
        }
    }

    /// Opens the prompt with its completions in the `*Completions*` pane.
    pub(super) fn with_pane(self) -> Self {
        Self { top: Some(0), ..self }
    }

    /// Returns the input before the cursor.
    pub(super) fn before(&self) -> &str {
        let after = self.input.chars().rev().take(self.after).map(char::len_utf8).sum::<usize>();
        &self.input[..self.input.len() - after]
    }

    /// Whether the input is a path that the names in its folder complete.
    pub(super) const fn takes_path(&self) -> bool {
        let is_for_folder = self.takes_folder();
        is_for_folder
            || matches!(
                self.purpose,
                Purpose::OpenFile
                    | Purpose::SaveAs { .. }
                    | Purpose::Target { .. }
                    | Purpose::LoadPlugin
                    | Purpose::Plugin { form: Form::File, .. }
            )
    }

    const fn takes_folder(&self) -> bool {
        matches!(
            self.purpose,
            Purpose::ListFolder
                | Purpose::MakeFolder
                | Purpose::TrustFolder
                | Purpose::Plugin { form: Form::Folder, .. }
        )
    }

    /// Whether a relative path starts at the home folder, and not at the folder of the file.
    pub(super) const fn is_from_home(&self) -> bool {
        matches!(self.purpose, Purpose::Plugin { .. })
    }

    /// Returns the input that the completions fit, without a name that `C-n` has written.
    pub(super) fn typed(&self) -> &str {
        self.typed.as_deref().unwrap_or(&self.input)
    }

    /// Returns the start of the input that a completion keeps, and the rest that it replaces. In a
    /// path, this is the last name.
    fn parts(&self) -> (&str, &str) {
        let typed = self.typed();
        let end = if self.takes_path() { path::name(path::last_full(typed)) } else { typed };
        typed.split_at(typed.len() - end.len())
    }

    /// Whether the input is a branch on a server, which can be a new one.
    const fn takes_branch(&self) -> bool {
        matches!(&self.purpose, Purpose::Elsewhere(own) if !matches!(own.deal, Deal::Fetch))
    }

    /// Whether a completion is selected. In a path or for a branch, `RET` accepts only the input itself,
    /// so that a new one can have the start of another name.
    const fn has_selection(&self) -> bool {
        !(self.takes_path() || self.takes_branch()) || self.typed.is_some()
    }

    /// Whether the input is a secret, which the window shows as asterisks.
    pub(super) const fn is_hidden(&self) -> bool {
        matches!(self.purpose, Purpose::Plugin { form: Form::Hidden, .. })
    }

    /// Returns the visible form of the input, or of the part before the cursor.
    pub(super) fn visible(&self, input: &str) -> String {
        if self.is_hidden() { "*".repeat(input.chars().count()) } else { input.to_owned() }
    }

    /// Replaces the input with an earlier text, or with a later one, and returns whether the prompt has
    /// such texts.
    fn recall(&mut self, is_older: bool) -> bool {
        let Purpose::Plugin { form: Form::Recall { earlier }, .. } = &self.purpose else {
            return false;
        };
        let place = self.recalled;
        self.recalled =
            if is_older { (place + 1).min(earlier.len()) } else { place.saturating_sub(1) };
        let text = earlier.iter().rev().nth(self.recalled.wrapping_sub(1));
        self.input = text.map_or_default(|text| plain_name(text));
        self.after = 0;
        true
    }

    fn insert(&mut self, text: &str) {
        self.input.insert_str(self.before().len(), text);
        self.start_again();
    }

    /// Returns the input with the cursor as a document.
    pub(super) fn document(&self) -> Document {
        let mut document = Document::new(Text::from(self.input.as_str()));
        let cursor = Selection::cursor(self.before().chars().count());
        document.select(&Selections::new(vec![cursor]));
        document
    }

    /// Sets the input and the cursor from a document.
    pub(super) fn take_document(&mut self, document: &Document) {
        let text = document.text();
        self.after = text.len() - document.selections().cursor();
        let input = text.to_string();
        if input != self.input {
            self.input = input;
            self.start_again();
        }
    }

    /// Runs a command for movement or editing on the input, with the same result as on a line of a
    /// file. Returns the text for the clipboard, which is empty for most commands.
    fn edit(&mut self, command: Command) -> String {
        let mut document = self.document();
        let mut cut = String::new();
        match command {
            Command::DeleteLeft => drop(document.delete_backward()),
            Command::DeleteRight => drop(document.delete_forward()),
            Command::DeleteWordLeft => drop(document.delete_word_backward()),
            Command::DeleteWordRight => drop(document.delete_word_forward()),
            Command::CutToEndOfLine => cut = joined(&document.kill_line().0),
            _ => {
                if let Some(motion) = command.motion() {
                    document.move_to(motion, false);
                }
            }
        }
        self.take_document(&document);
        cut
    }

    pub(super) const fn is_question(&self) -> bool {
        self.purpose.is_question()
    }

    /// Returns the index of the completion that `RET` accepts.
    pub(super) const fn chosen(&self) -> usize {
        self.chosen
    }

    pub(super) const fn has_pane(&self) -> bool {
        self.top.is_some()
    }

    /// Returns the places of a search that depends on the input, with the input.
    pub(super) const fn searched(&mut self) -> Option<(&mut Places, &String)> {
        match &mut self.purpose {
            Purpose::Visit(places) if places.query.is_some() => Some((places, &self.input)),
            _ => None,
        }
    }

    const fn query(&self) -> Option<&Query> {
        match &self.purpose {
            Purpose::Visit(places) => places.query.as_ref(),
            Purpose::Choose(choices) => choices.query.as_ref(),
            _ => None,
        }
    }

    pub(super) const fn query_mut(&mut self) -> Option<&mut Query> {
        match &mut self.purpose {
            Purpose::Visit(places) => places.query.as_mut(),
            Purpose::Choose(choices) => choices.query.as_mut(),
            _ => None,
        }
    }

    /// Returns the completions that the prompt has by itself.
    fn own_offers(&self) -> Vec<Choice> {
        match &self.purpose {
            Purpose::OpenInProject(finder) => {
                let choice = |(index, path)| Choice {
                    name: path::name(path).into(),
                    detail: String::new(),
                    help: path::folder(path).unwrap_or_default().into(),
                    goal: Goal::Choice(index),
                };
                finder.found().map(choice).collect()
            }
            Purpose::Options(options) => {
                let choice = |(index, own): (usize, &Pick)| Choice {
                    name: own.letter.into(),
                    detail: own.name.clone(),
                    help: own.help.clone(),
                    goal: Goal::Choice(index),
                };
                options.offers().iter().enumerate().map(choice).collect()
            }
            Purpose::Elsewhere(own) => {
                let choice = |name| Choice {
                    name,
                    detail: String::new(),
                    help: String::new(),
                    goal: if own.deal == Deal::Fetch { Goal::Remote } else { Goal::Name },
                };
                own.names(self.typed()).into_iter().map(choice).collect()
            }
            Purpose::Branch(own) => {
                let choice = |(index, own): (usize, Listed)| Choice {
                    name: own.name,
                    detail: own.upstream,
                    help: own.title,
                    goal: Goal::Choice(index),
                };
                own.matches(self.typed()).into_iter().map(choice).collect()
            }
            Purpose::Stash(own) => {
                let choice = |(index, name, detail)| Choice {
                    name,
                    detail,
                    help: String::new(),
                    goal: Goal::Choice(index),
                };
                own.matches(self.typed()).into_iter().map(choice).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Whether the prompt accepts only one of its completions. The ID of a plugin that is not in
    /// the catalog is also accepted.
    fn needs_choice(&self) -> bool {
        match self.purpose {
            Purpose::RunCommand
            | Purpose::OpenInProject(_)
            | Purpose::SwitchFile
            | Purpose::RestorePlugin
            | Purpose::RemovePlugin
            | Purpose::SelectTheme
            | Purpose::SelectModeLine
            | Purpose::SelectKeys
            | Purpose::Visit(_)
            | Purpose::Choose(_)
            | Purpose::Act { .. } => true,
            Purpose::Elsewhere(ref own) => own.deal == Deal::Fetch,
            Purpose::Branch(ref own) => own.needs_choice(),
            Purpose::Stash(ref own) => own.needs_choice(),
            Purpose::InstallPlugin => !is_id(&self.input),
            _ => false,
        }
    }

    /// Selects the best match again after a change of the input.
    fn start_again(&mut self) {
        self.chosen = 0;
        self.top = self.top.map(|_| 0);
        self.typed = None;
        self.find_files();
    }
}

#[derive(Clone, Debug)]
enum Goal {
    Command(Command),
    PluginCommand(String),
    Buffer(Buffer),
    /// A name in the folder of a path, which only completes the input.
    Name,
    Plugin(String),
    /// A folder, or `None` for the first environment of the project.
    Environment(FileId, Option<String>),
    /// The plugin ID of a theme, or `None` for the look without one.
    Theme(Option<String>),
    /// The plugin ID of a key table, or `None` for the usual keys.
    Keys(Option<String>),
    Action(Here, ActionId),
    /// The index of a place.
    Place(usize),
    /// The index of a choice of a plugin, or of an option of a question.
    Choice(usize),
    Remote,
    /// The plugin ID of a mode line, or `None` for the one of Emacs.
    ModeLine(Option<String>),
}

/// A completion in a prompt.
#[derive(Clone, Debug)]
struct Choice {
    name: String,
    /// The key binding of a command, the path of a file whose name is not unique, or the version
    /// or the file extensions of a plugin.
    detail: String,
    help: String,
    goal: Goal,
}

impl Editor {
    pub(super) fn ask(&mut self, label: String, purpose: Purpose) {
        self.prompt = Some(Prompt::new(label, String::new(), purpose));
    }

    /// Opens the next prompt in the queue that is due, unless a prompt is already open.
    pub(super) fn ask_next(&mut self) {
        if self.prompt.is_none() {
            let next = self.questions.iter().position(|prompt| self.is_due(prompt));
            self.prompt = next.and_then(|next| self.questions.remove(next));
        }
    }

    /// Returns the commands that match the input of `M-x`, with the best match first. Among equal
    /// matches, the last used command comes first. A name in Emacs matches only from its start, so
    /// that the list stays short.
    fn commands_for(&self, input: &str) -> Vec<Choice> {
        let own = |command: Command| {
            let lists = LISTING_KEYS.iter().chain(RESULT_KEYS).chain(PLUGIN_LIST_KEYS);
            let lists = lists.chain(GIT_STATUS_KEYS).chain(GIT_MESSAGE_KEYS);
            let mut keys = DEFAULT_KEYS.iter().chain(TERMINAL_KEYS).chain(lists);
            let keys = keys.find(|(_, bound)| *bound == command);
            Choice {
                name: command.name().into(),
                detail: keys.map_or("", |(keys, _)| keys).into(),
                help: command.help().into(),
                goal: Goal::Command(command),
            }
        };
        let of_plugin = |command: &CodeCommand| Choice {
            name: command.name.clone(),
            detail: command.keys.first().cloned().unwrap_or_default(),
            help: command.help.clone(),
            goal: Goal::PluginCommand(command.name.clone()),
        };
        let aliases = |choice: &Choice| match choice.goal {
            Goal::Command(command) => Some(command.aliases(input)),
            _ => None,
        };
        let all = Command::ALL.iter().copied().map(own);
        let mut found: Vec<_> = all.chain(self.code.commands().map(of_plugin)).collect();
        found.retain(|choice| {
            input.split_whitespace().all(|part| choice.name.contains(part))
                || aliases(choice).is_some_and(|mut aliases| aliases.next().is_some())
        });
        found.sort_by_cached_key(|choice| {
            let name = &choice.name;
            let aliases: Vec<_> = aliases(choice).into_iter().flatten().collect();
            let is_exact = name == input || aliases.contains(&input);
            let age = self.recent.iter().position(|recent| recent == name);
            let is_part = !name.starts_with(input) && aliases.is_empty();
            (name != input, !is_exact, !name.starts_with(input), is_part, age.unwrap_or(usize::MAX))
        });
        if let Some(command) = self.short_name(input) {
            found.retain(|choice| choice.name != command.name());
            found.insert(0, own(command));
        }
        found
    }

    /// Sets the names of the commands that were run with `M-x`, with the latest first.
    pub fn set_recent(&mut self, names: &[String]) {
        self.recent = names.to_vec();
    }

    /// Returns the completions of the prompt. Their order does not depend on the selected one.
    fn offered(&self) -> Vec<Choice> {
        let Some(prompt @ Prompt { input, purpose, .. }) = &self.prompt else { return Vec::new() };
        if let Some(names) = prompt.names.as_ref().filter(|_| prompt.takes_path()) {
            let choice = |name: &str| Choice {
                name: name.into(),
                detail: String::new(),
                help: String::new(),
                goal: Goal::Name,
            };
            let names = names.starting_with(prompt.parts().1, prompt.takes_folder());
            return names.into_iter().map(choice).collect();
        }
        match purpose {
            Purpose::RunCommand => self.commands_for(input),
            Purpose::SwitchFile => {
                let buffers = self.buffers(input);
                let label = |buffer| self.label(buffer);
                let choice = |&buffer: &Buffer| {
                    let same = buffers.iter().filter(|other| label(**other) == label(buffer));
                    let help = self.about(buffer);
                    Choice {
                        name: label(buffer).into(),
                        detail: if same.count() > 1 { help } else { "" }.into(),
                        help: help.into(),
                        goal: Goal::Buffer(buffer),
                    }
                };
                buffers.iter().map(choice).collect()
            }
            Purpose::SelectEnvironment { file, found } => {
                let choice = |Offer { name, detail, help, folder }| Choice {
                    name,
                    detail: detail.into(),
                    help: help.into(),
                    goal: Goal::Environment(*file, folder),
                };
                found.offers(input).into_iter().map(choice).collect()
            }
            Purpose::InstallPlugin | Purpose::RestorePlugin | Purpose::RemovePlugin => {
                let choice = |(name, detail): (String, String)| Choice {
                    goal: Goal::Plugin(name.clone()),
                    help: String::new(),
                    name,
                    detail,
                };
                self.plugin_choices(purpose, input).into_iter().map(choice).collect()
            }
            Purpose::SelectTheme => {
                let choice = |look| choice_of(look, "The look without a theme.", Goal::Theme);
                self.themes.fitting(input).into_iter().map(choice).collect()
            }
            Purpose::SelectModeLine => {
                let choice = |look| choice_of(look, "The mode line of Emacs.", Goal::ModeLine);
                self.mode_lines.fitting(input).into_iter().map(choice).collect()
            }
            Purpose::SelectKeys => {
                let choice = |look| choice_of(look, "The usual keys.", Goal::Keys);
                self.key_tables.fitting(input).into_iter().map(choice).collect()
            }
            Purpose::Visit(Places { list, query, .. }) => {
                let choice = |(index, place): (usize, &Place)| Choice {
                    name: place.name.clone(),
                    detail: place.detail.clone(),
                    help: place.help.clone(),
                    goal: Goal::Place(index),
                };
                let fits = |(_, Place { name, detail, .. }): &(usize, &Place)| match query {
                    Some(query) => query.fits(name),
                    None => has_words(&format!("{name} {detail}"), input),
                };
                list.iter().enumerate().filter(fits).map(choice).collect()
            }
            Purpose::Act { here, actions, .. } => {
                let choice = |action: &Action| Choice {
                    name: action.title.clone(),
                    detail: kind(action.kind).into(),
                    help: String::new(),
                    goal: Goal::Action(*here, action.id),
                };
                let fits = |action: &&Action| has_words(&action.title, input);
                actions.iter().filter(fits).map(choice).collect()
            }
            Purpose::Choose(Choices { list, query, .. }) => {
                let choices = list.iter().enumerate().map(|(index, choice)| Choice {
                    name: plain_name(&choice.name),
                    detail: choice.detail.clone(),
                    help: choice.help.clone(),
                    goal: Goal::Choice(index),
                });
                let fits = |Choice { name, detail, .. }: &Choice| match query {
                    Some(query) => query.fits(name),
                    None => has_words(&format!("{name} {detail}"), input),
                };
                choices.filter(fits).collect()
            }
            _ => prompt.own_offers(),
        }
    }

    /// Returns the completions of the prompt, each with a detail such as its key binding. The first
    /// one is the one that `RET` accepts.
    pub fn offers(&self) -> Vec<(String, String)> {
        let mut choices = self.offered();
        let chosen = self.prompt.as_ref().map_or(0, |prompt| prompt.chosen);
        if chosen < choices.len() {
            choices.rotate_left(chosen);
        }
        choices.into_iter().map(|choice| (choice.name, choice.detail)).collect()
    }

    /// Returns the completion that `RET` accepts, for the minibuffer. If nothing matches in a
    /// prompt with completions, the count is 0. While a search waits for its first result, there is
    /// no hint.
    pub(super) fn hint(&self) -> Option<Hint> {
        if self.is_replacing() {
            return self.hint_of_replacement();
        }
        if self.is_searching_project() {
            return self.hint_of_project_search();
        }
        let prompt = self.prompt.as_ref()?;
        let has_pane = prompt.has_pane();
        // The label of a question names all options. After the name of a branch, which can come from the
        // editor, the rest of another name would look like a part of it.
        if prompt.is_question() || (prompt.takes_branch() && !has_pane) {
            return None;
        }
        let choices = self.offered();
        let Some(choice) = choices.get(prompt.chosen) else {
            let query = prompt.query();
            let (is_done, about) = match &prompt.purpose {
                Purpose::OpenInProject(finder) => (finder.is_done(), finder.about_missing()),
                _ => (
                    query.is_none_or(Query::is_done),
                    query.map_or_default(|query| query.problem.clone()),
                ),
            };
            let hint = || Hint { about, has_pane, ..Hint::default() };
            return (prompt.needs_choice() && is_done).then(hint);
        };
        let (_, end) = prompt.parts();
        // After the folder itself, a name would look like a part of the input.
        if prompt.takes_path() && end.is_empty() && !has_pane && !prompt.has_selection() {
            return None;
        }
        let rest = if prompt.takes_path() && prompt.has_selection() {
            Some(String::new())
        } else {
            choice.name.strip_prefix(end).map(str::to_owned)
        };
        let finder = match &prompt.purpose {
            Purpose::OpenInProject(finder) => Some(finder),
            _ => None,
        };
        let is_path = finder.is_some() || matches!(choice.goal, Goal::Buffer(_));
        let parts = [choice.detail.as_str(), choice.help.as_str()];
        // The detail of a file repeats the path in `help`.
        let parts = parts.into_iter().skip(usize::from(is_path)).filter(|part| !part.is_empty());
        Some(Hint {
            rest: rest.unwrap_or_else(|| format!(" \u{2192} {}", choice.name)),
            about: parts.collect::<Vec<_>>().join("   "),
            is_path,
            place: prompt.chosen + 1,
            count: finder.map_or(choices.len(), |finder| finder.count()),
            has_pane,
        })
    }

    /// Whether the prompt has a completion that `RET` accepts.
    pub(super) fn has_choice(&self) -> bool {
        let chosen = self.prompt.as_ref().map_or(0, |prompt| prompt.chosen);
        chosen < self.offered().len()
    }

    /// Returns the index of the choice of a plugin that `RET` accepts.
    pub(super) fn chosen_index(&self) -> Option<usize> {
        match self.offered().get(self.prompt.as_ref()?.chosen)?.goal {
            Goal::Choice(index) => Some(index),
            _ => None,
        }
    }

    /// Returns the position of the place that `RET` accepts.
    pub(super) fn chosen_spot(&self) -> Option<Spot> {
        let Prompt { chosen, purpose: Purpose::Visit(places), .. } = self.prompt.as_ref()? else {
            return None;
        };
        match self.offered().get(*chosen)?.goal {
            Goal::Place(index) => Some(places.list[index].spot.clone()),
            _ => None,
        }
    }

    /// Returns the code action that `RET` accepts.
    pub(super) fn chosen_action(&self) -> Option<(Here, ActionId)> {
        let Prompt { chosen, purpose: Purpose::Act { .. }, .. } = self.prompt.as_ref()? else {
            return None;
        };
        match self.offered().get(*chosen)?.goal {
            Goal::Action(here, action) => Some((here, action)),
            _ => None,
        }
    }

    /// Returns the height of the list in a pane with at most `height` rows. A complete list is only
    /// as high as all of its entries, unless it covers another pane. This does not depend on the
    /// input, so that the text above the list does not move. A list of code actions has at most half
    /// of the rows, because their diff is below it.
    fn list_height(&self, height: usize) -> usize {
        let count = match self.prompt.as_ref().map(|prompt| &prompt.purpose) {
            Some(Purpose::Act { actions, .. }) => return actions.len().min(height.div_ceil(2)),
            _ if self.has_pane() => height,
            Some(Purpose::Visit(Places { list, query: None, .. })) => list.len(),
            Some(Purpose::Choose(Choices { list, query: None, .. })) => list.len(),
            Some(Purpose::Options(options)) => options.offers().len(),
            Some(Purpose::Branch(own)) => own.list().len(),
            Some(Purpose::Stash(own)) => own.matches("").len(),
            Some(Purpose::SelectTheme) => self.themes.fitting("").len(),
            Some(Purpose::SelectModeLine) => self.mode_lines.fitting("").len(),
            Some(Purpose::SelectKeys) => self.key_tables.fitting("").len(),
            Some(Purpose::SwitchFile) => self.buffers("").len(),
            Some(Purpose::OpenInProject(finder)) => finder.len(),
            _ => height,
        };
        count.clamp(1, height)
    }

    /// Returns the diff of the selected code action, cut to the rows and cells below the list.
    fn diff_below(&self, list_height: usize, [height, width]: [usize; 2]) -> Vec<DiffLine> {
        let Some(Purpose::Act { outcomes, .. }) =
            self.prompt.as_ref().map(|prompt| &prompt.purpose)
        else {
            return Vec::new();
        };
        let chosen = self.chosen_action();
        let own = outcomes.iter().find(|(action, _)| chosen.is_some_and(|(_, own)| own == *action));
        let Some((_, Outcome { lines, .. })) = own else { return Vec::new() };
        let room = height.saturating_sub(list_height + 1);
        if room == 0 {
            return Vec::new();
        }
        let shown = if lines.len() > room { room - 1 } else { lines.len() };
        let mut diff = lines[..shown].to_vec();
        if shown < lines.len() {
            let text = format!("\u{2026} {} more lines", lines.len() - shown);
            diff.push(DiffLine { kind: DiffKind::Note, text });
        }
        for line in &mut diff {
            line.text = cut(&line.text, width.saturating_sub(2));
        }
        diff
    }

    /// Returns the `*Completions*` pane with at most this size, if it is open.
    pub(super) fn completions_pane(&self, most: Extent) -> Option<DocumentationPane> {
        let Extent { rows: height, cells, .. } = most;
        let prompt = self.prompt.as_ref()?;
        let choices = self.offered();
        let list_height = self.list_height(height);
        let has_diff = matches!(prompt.purpose, Purpose::Act { .. });
        let height = if has_diff { height } else { list_height };
        let top = prompt.top?.min(choices.len().saturating_sub(list_height));
        let (detail_cell, details) = described(&choices);
        let room = cells.saturating_sub(detail_cell);
        let shown = choices.iter().skip(top).take(list_height);
        Some(DocumentationPane {
            rows: shown.map(|choice| Row::plain(&choice.name)).collect(),
            details: details
                .iter()
                .skip(top)
                .take(list_height)
                .map(|text| cut(text, room))
                .collect(),
            detail_cell,
            chosen: prompt
                .chosen
                .checked_sub(top)
                .filter(|row| *row < list_height && prompt.has_selection()),
            diff: self.diff_below(list_height, [height, cells]),
            diff_row: list_height + 1,
            height,
            mode: ModeLine {
                part: mode::part(top, list_height, choices.len()),
                ..Documentation::completions("").mode()
            },
            key_help: "",
        })
    }

    /// Selects the next or the previous completion, and wraps around at the ends.
    fn choose(&mut self, forward: bool) {
        let choices = self.offered();
        let count = choices.len().max(1);
        let Some(prompt) = &self.prompt else { return };
        let chosen = match (prompt.has_selection(), forward) {
            (true, true) => (prompt.chosen + 1) % count,
            (true, false) => (prompt.chosen + count - 1) % count,
            (false, true) => 0,
            (false, false) => count - 1,
        };
        self.choose_among(&choices, chosen);
    }

    /// Selects the completion in a clicked row of the pane. If it is already selected, a click is the
    /// same as `RET`. Returns `None` if the pane does not show completions.
    pub(super) fn click_completion(&mut self, at: Option<(usize, usize)>) -> Option<Vec<Effect>> {
        let prompt = self.prompt.as_ref()?;
        let choices = self.offered();
        let height = self.list_height(self.pane_height());
        let top = prompt.top?.min(choices.len().saturating_sub(height));
        let row = at.map(|(row, _)| row).filter(|row| *row < height.min(choices.len()));
        let Some(chosen) = row.map(|row| top + row) else { return Some(Vec::new()) };
        if prompt.has_selection() && prompt.chosen == chosen {
            return Some(self.finish_prompt());
        }
        self.choose_among(&choices, chosen);
        Some(Vec::new())
    }

    /// Selects a completion. In a path, its name replaces the typed one.
    fn choose_among(&mut self, choices: &[Choice], chosen: usize) {
        self.choose_at(chosen);
        if let Some(Choice { name, goal: Goal::Name, .. }) = choices.get(chosen)
            && let Some(prompt) = &mut self.prompt
        {
            let typed = prompt.typed().to_owned();
            prompt.input = format!("{}{name}", prompt.parts().0);
            (prompt.typed, prompt.after) = (Some(typed), 0);
        }
    }

    /// Selects a completion by its index, and scrolls it into view.
    pub(super) fn choose_at(&mut self, chosen: usize) {
        let height = self.list_height(self.pane_height());
        let Some(prompt) = &mut self.prompt else { return };
        prompt.chosen = chosen;
        let first = (prompt.chosen + 1).saturating_sub(height);
        prompt.top = prompt.top.map(|top| top.clamp(first, prompt.chosen));
    }

    pub(super) fn scroll_completions(&mut self, lines: isize) {
        let last = self.offered().len().saturating_sub(self.list_height(self.pane_height()));
        if let Some(Prompt { top: Some(top), .. }) = &mut self.prompt {
            *top = top.saturating_add_signed(lines).min(last);
        }
    }

    /// Completes the only match, or the common prefix of several matches. If the input already has
    /// that prefix, this opens the `*Completions*` pane.
    pub(super) fn complete_prompt(&mut self) {
        if let Some(prompt) = &mut self.prompt {
            // The name that `C-n` has written becomes a part of the input.
            if prompt.typed.is_some() {
                return prompt.start_again();
            }
            if prompt.names.as_mut().is_some_and(Names::delay) {
                return;
            }
        }
        if self.waits_for_files(false) {
            return;
        }
        let choices = self.offered();
        if let [only] = choices.as_slice() {
            self.complete_to(only);
            return;
        }
        let height = self.list_height(self.pane_height());
        let names: Vec<_> = choices.into_iter().map(|choice| choice.name).collect();
        let Some(prompt) = &mut self.prompt else { return };
        let (start_of_path, end) = prompt.parts();
        let starts = |name: &&String| name.starts_with(end);
        let mut fitting: Vec<_> = names.iter().filter(starts).collect();
        if fitting.is_empty() {
            fitting = names.iter().collect();
        }
        let Some(first) = fitting.first() else { return };
        let common = fitting.iter().fold(first.as_str(), |common, name| start(common, name));
        if common.len() > end.len() && common.to_lowercase().contains(&end.to_lowercase()) {
            let completed = format!("{start_of_path}{common}");
            self.write_in_prompt(&completed);
        } else if prompt.top.is_none() {
            prompt.top = Some((prompt.chosen + 1).saturating_sub(height));
            self.file_mut().follows = true;
        }
    }

    /// Completes the name of the only match, or its path if other files have the same name.
    fn complete_to(&mut self, only: &Choice) {
        let path = match only.goal {
            // The input can be a longer name from Emacs.
            Goal::Command(_) | Goal::PluginCommand(_) => return self.write_in_prompt(&only.name),
            Goal::Name => {
                let start = self.prompt.as_ref().map_or("", |prompt| prompt.parts().0);
                let completed = format!("{start}{}", only.name);
                return self.write_in_prompt(&completed);
            }
            Goal::Buffer(buffer) => self.about(buffer).to_owned(),
            Goal::Plugin(_)
            | Goal::Environment(..)
            | Goal::Theme(_)
            | Goal::ModeLine(_)
            | Goal::Keys(_)
            | Goal::Action(..)
            | Goal::Place(_)
            | Goal::Remote
            | Goal::Choice(_) => String::new(),
        };
        let Some(typed) = self.prompt.as_ref().map(|prompt| prompt.input.clone()) else { return };
        for text in [&only.name, &path] {
            if text.len() <= typed.len() {
                continue;
            }
            self.write_in_prompt(text);
            if self.offered().len() == 1 {
                return;
            }
        }
        self.write_in_prompt(&typed);
    }

    fn write_in_prompt(&mut self, text: &str) {
        if let Some(prompt) = &mut self.prompt {
            text.clone_into(&mut prompt.input);
            prompt.after = 0;
            prompt.start_again();
        }
    }

    /// Closes the `*Completions*` pane of a prompt that has closed. The buffer is kept.
    fn close_completions(&mut self, pane: Option<DocumentationPane>) {
        let Some(pane) = pane else { return };
        self.file_mut().follows = true;
        if !self.has_pane() {
            self.leaving = Some(Pane::Documentation(Box::new(pane)));
        }
    }

    /// Saves the completions in the `*Completions*` buffer, if their pane is open.
    fn keep_completions(&mut self) {
        if self.prompt.as_ref().is_none_or(|prompt| prompt.top.is_none()) {
            return;
        }
        let choices = self.offered();
        let (detail_cell, details) = described(&choices);
        let lines = choices.iter().zip(details).map(|(Choice { name, .. }, detail)| {
            let gap = detail_cell - length(name);
            format!("{name}{:gap$}{detail}", "")
        });
        let text = lines.collect::<Vec<_>>().join("\n");
        self.covers.completions = Some(Documentation::completions(&text));
    }

    /// Passes a key to the prompt.
    pub(super) fn press_in_prompt(&mut self, key: Key) -> Vec<Effect> {
        if self.is_searching() {
            return self.press_in_search(key);
        }
        if self.asks_for_letters() {
            return self.press_in_letters(key);
        }
        if !self.chord.is_empty() || self.leaves_prompt(key) {
            return self.press_to_leave(key);
        }
        if self.is_replacing() {
            return self.press_in_replacement(key);
        }
        if self.is_searching_project() {
            return self.press_in_project_search(key);
        }
        let mut effects = self.ask_for_names();
        if let Some(names) = self.prompt.as_mut().and_then(|prompt| prompt.names.as_mut()) {
            names.cancel_delay();
        }
        effects.extend(self.with_completions(|editor| editor.press_in_line(key)));
        effects.extend(self.ask_for_names());
        effects.extend(self.ask_for_matches());
        effects.extend(self.ask_for_outcome());
        effects
    }

    /// Whether a key starts the sequence of a command outside the prompt, such as `C-x o`. The keys of
    /// a mode, such as those of Vim, have their own meaning.
    fn leaves_prompt(&self, key: Key) -> bool {
        key.typed().is_none()
            && self.mode().is_none()
            && !self.keys.contains_key([key].as_slice())
            && self.sequences().any(|keys| keys.len() > 1 && keys[0] == key)
    }

    /// Returns the key sequences of all commands for the current file.
    fn sequences(&self) -> impl Iterator<Item = &Vec<Key>> {
        let own = self.own_keys().into_iter().flat_map(HashMap::keys);
        let plugin = self.plugin_keys().into_iter().flat_map(HashMap::keys);
        let document = self.document_keys().map(|(keys, _)| keys);
        self.keys.keys().chain(own).chain(plugin).chain(document)
    }

    /// Continues the sequence of a command outside the prompt. The complete sequence closes the prompt
    /// without its action, and then runs the command.
    fn press_to_leave(&mut self, key: Key) -> Vec<Effect> {
        if key == CANCEL || key.name == Name::Escape {
            self.chord.clear();
            return Vec::new();
        }
        self.chord.push(key);
        if !self.sequences().any(|keys| *keys == self.chord) {
            if !self.sequences().any(|keys| keys.starts_with(&self.chord)) {
                self.message = format!("{} is undefined", shown(&self.chord));
                self.chord.clear();
            }
            return Vec::new();
        }
        let keys = std::mem::take(&mut self.chord);
        let mut effects = self.leave_prompt();
        if self.prompt.is_none() {
            effects.extend(keys.into_iter().flat_map(|key| self.press_one(key)));
        }
        effects
    }

    /// Closes the prompt without its action. The results of a search in the project stay.
    fn leave_prompt(&mut self) -> Vec<Effect> {
        if self.keep_results() { Vec::new() } else { self.press_in_prompt(CANCEL) }
    }

    /// Runs an action that can close the prompt, and then closes the `*Completions*` pane too.
    pub(super) fn with_completions(
        &mut self,
        act: impl FnOnce(&mut Self) -> Vec<Effect>,
    ) -> Vec<Effect> {
        let pane = self.completions_pane(self.tool_extent());
        self.keep_completions();
        let effects = act(self);
        if self.prompt.as_ref().is_none_or(|prompt| !prompt.has_pane()) {
            self.close_completions(pane);
        }
        effects
    }

    pub(super) fn press_in_line(&mut self, key: Key) -> Vec<Effect> {
        self.pending.push(key);
        if let Some(effects) = self.press_in_mode(true).or_else(|| self.press_in_mode(false)) {
            return effects;
        }
        self.pending.clear();
        self.drop_command();
        let types = self.types();
        if key.alt
            && !key.control
            && key.name == Name::Character('i')
            && let Some(effects) = self.toggle_ignored()
        {
            return effects;
        }
        let Some(prompt) = &mut self.prompt else { return Vec::new() };
        if key == CANCEL || key.name == Name::Escape {
            return self.cancel_prompt();
        }
        if prompt.purpose.is_question() {
            return self.answer(key);
        }
        if key.typed().is_some() && !types {
            return Vec::new();
        }
        if let Some(character) = key.typed() {
            prompt.insert(character.encode_utf8(&mut [0; 4]));
            return Vec::new();
        }
        let bound = |key: Key| self.keys.get([key].as_slice()).copied();
        let command = bound(key).or_else(|| bound(Key { shift: false, ..key }));
        // Without completions, the arrow keys move the cursor.
        let is_arrow = matches!(key.name, Name::Left | Name::Right) && !key.control && !key.alt;
        let chooses = is_arrow && !prompt.takes_path() && !self.offered().is_empty();
        match command {
            Some(Command::Right) if chooses => self.choose(true),
            Some(Command::Left) if chooses => self.choose(false),
            Some(command) => return self.run_in_line(command),
            None => {}
        }
        Vec::new()
    }

    /// Shows an earlier or a later text in a prompt that keeps its texts.
    fn recall(&mut self, is_older: bool) -> bool {
        self.prompt.as_mut().is_some_and(|prompt| prompt.recall(is_older))
    }

    /// Runs a command in the prompt, where some of them have another meaning.
    pub(super) fn run_in_line(&mut self, command: Command) -> Vec<Effect> {
        match command {
            Command::Cancel => return self.cancel_prompt(),
            Command::NewLine => return self.finish_prompt(),
            Command::Indent | Command::Outdent => self.complete_prompt(),
            Command::Down | Command::Up if self.recall(command == Command::Up) => {}
            Command::Down => self.choose(true),
            Command::Up => self.choose(false),
            Command::Paste => return vec![Effect::Paste],
            command => {
                let cut = self.prompt.as_mut().map_or_default(|prompt| prompt.edit(command));
                let is_hidden = self.prompt.as_ref().is_some_and(Prompt::is_hidden);
                if !cut.is_empty() && !is_hidden {
                    return vec![Effect::Copy(cut)];
                }
            }
        }
        Vec::new()
    }

    /// Closes the prompt without an answer.
    fn cancel_prompt(&mut self) -> Vec<Effect> {
        let purpose = self.prompt.take().map(|prompt| prompt.purpose);
        if let Some((plugin, question)) = purpose.as_ref().and_then(Purpose::of_plugin) {
            return self.answer_plugin(plugin, question, None);
        }
        self.stay(purpose.as_ref());
        Vec::new()
    }

    /// Inserts the first line of the pasted string into the prompt, unless the prompt is a
    /// question. Returns whether a prompt is open.
    pub(super) fn paste_in_prompt(&mut self, text: &str) -> bool {
        if self.asks_for_letters() {
            self.paste_letters(text);
            return true;
        }
        let Some(prompt) = &mut self.prompt else { return false };
        if !prompt.purpose.is_question() {
            prompt.insert(text.lines().next().unwrap_or_default());
        }
        self.search_again();
        self.read_new_text();
        true
    }

    /// Handles a key as the answer to a yes or no question of a command.
    fn answer(&mut self, key: Key) -> Vec<Effect> {
        let Some(prompt) = self.prompt.take() else { return Vec::new() };
        match (key.typed(), &prompt.purpose) {
            (_, Purpose::Options(_)) => return self.answer_option(prompt, key),
            (Some('y'), Purpose::Overwrite { file }) => return self.write(*file, true),
            (Some('y'), Purpose::OverwriteOther { file, path: Some(path) }) => {
                return self.save_as(*file, path.clone(), true);
            }
            (Some('y'), Purpose::Revert { file }) => return self.revert(*file),
            (Some('y'), Purpose::QuitAnyway) => return self.ask_about_plugins(),
            (Some('y'), Purpose::QuitWithPlugins) => return self.ask_about_program(),
            (Some('y'), Purpose::StopCode) => return self.close_current(),
            (Some('y'), Purpose::QuitWithProgram { program: Some(_) }) => return self.quit(),
            (Some('y'), Purpose::Plugin { plugin, question, .. }) => {
                return self.answer_plugin(plugin, *question, Some(Answer::Confirmed(true)));
            }
            (Some('n'), Purpose::Plugin { plugin, question, .. }) => {
                return self.answer_plugin(plugin, *question, Some(Answer::Confirmed(false)));
            }
            (Some('y'), Purpose::EndTerminal { program: Some(_) }) => return self.end_terminal(),
            (Some('s'), Purpose::CloseChanged { file: Some(file) }) => {
                return self.save_and_close(*file);
            }
            (Some('d'), Purpose::CloseChanged { file }) => return self.close(*file),
            (Some('y'), Purpose::Work { task: Some(task) }) => return self.start(task.clone()),
            (Some('y'), Purpose::TakeBack { work }) => return self.take_back(*work),
            (Some('y'), Purpose::Git(question)) => return self.agree_in_git(question.clone()),
            (Some('y'), Purpose::ConfirmRemoval { id }) => return self.remove_plugin(id),
            (
                Some('n'),
                Purpose::EndTerminal { program: None }
                | Purpose::QuitWithProgram { program: None }
                | Purpose::OverwriteOther { path: None, .. },
            ) => {}
            (Some('n'), _) => {
                self.stay(Some(&prompt.purpose));
                return Vec::new();
            }
            (_, Purpose::Work { .. }) => {
                let effects = self.read_plan(key);
                self.prompt = Some(prompt);
                return effects;
            }
            _ => {}
        }
        self.prompt = Some(prompt);
        Vec::new()
    }

    /// Cancels the operation that a question was about. A file that was to close after a save stays
    /// open.
    fn stay(&mut self, purpose: Option<&Purpose>) {
        match purpose {
            Some(Purpose::Overwrite { file }) => {
                if let Some(index) = self.index(*file) {
                    self.files[index].closes = false;
                }
            }
            Some(Purpose::Work { task: Some(task) }) => drop(self.take_plan(task)),
            _ => {}
        }
    }

    /// Moves a command to the start of the recent ones.
    fn remember(&mut self, name: &str) -> Effect {
        self.recent.retain(|recent| recent != name);
        self.recent.insert(0, name.to_owned());
        Effect::Remember(name.to_owned())
    }

    /// Opens the file at the path in the input of a prompt.
    pub(super) fn open_typed(&mut self, input: &str) -> Vec<Effect> {
        self.in_pane = false;
        self.open(&path::from_prompt(self.folder(), input))
    }

    pub(super) fn finish_prompt(&mut self) -> Vec<Effect> {
        if self.waits_for_matches() || self.waits_for_files(true) {
            return Vec::new();
        }
        let chosen = self.prompt.as_ref().map_or(0, |prompt| prompt.chosen);
        let choice = self.offered().into_iter().nth(chosen);
        let (name, goal) = choice.map(|choice| (choice.name, choice.goal)).unzip();
        // The input of a path already has the selected name.
        let goal = goal.filter(|goal| !matches!(goal, Goal::Name));
        let Some(Prompt { input, purpose, .. }) = self.prompt.take() else { return Vec::new() };
        if matches!(purpose, Purpose::RunCommand)
            && let Some(effects) = self.run_short(&input)
        {
            return effects;
        }
        match (purpose, goal) {
            (_, Some(Goal::Command(command))) => {
                let mut effects = vec![self.remember(command.name())];
                effects.extend(self.run(command));
                effects
            }
            (_, Some(Goal::PluginCommand(name))) => {
                let mut effects = vec![self.remember(&name)];
                effects.extend(self.run_plugin_command(&name));
                effects
            }
            (_, Some(Goal::Buffer(buffer))) => self.go_to_buffer(buffer),
            (purpose, Some(Goal::Plugin(id))) => self.choose_plugin(&purpose, &id),
            (_, Some(Goal::Environment(file, folder))) => self.use_environment(file, folder),
            (_, Some(Goal::Theme(id))) => self.keep_theme(id),
            (_, Some(Goal::ModeLine(id))) => self.keep_mode_line(id),
            (_, Some(Goal::Keys(id))) => self.keep_keys(id),
            (Purpose::Elsewhere(own), Some(_)) => {
                self.go_elsewhere(&own, &name.unwrap_or_default())
            }
            (Purpose::Options(options), Some(Goal::Choice(index))) => {
                let act = options.offers().get(index).map(|own| own.act.clone());
                act.map_or_default(|act| self.agree_in_git(act))
            }
            (Purpose::Branch(own), Some(Goal::Choice(index))) => self.choose_branch(own, index),
            (Purpose::Stash(own), Some(Goal::Choice(index))) => self.choose_stash(own, index),
            (Purpose::OpenInProject(finder), Some(Goal::Choice(index))) => {
                self.open_in_project(&finder, index)
            }
            // Git has a title of its own for an empty message.
            (Purpose::Stash(own), None) if !own.needs_choice() => self.save_in_stash(own, &input),
            (purpose, Some(Goal::Place(index))) => self.visit(purpose, index),
            (purpose, Some(Goal::Choice(index))) => self.answer_choice(purpose, index),
            (Purpose::Choose(choices), None) => self.refuse_choice(&choices, &input),
            (purpose, Some(Goal::Action(here, action))) => {
                let outcomes = match purpose {
                    Purpose::Act { outcomes, .. } => outcomes,
                    _ => Vec::new(),
                };
                self.act(here, action, name.unwrap_or_default(), outcomes)
            }
            (Purpose::ListFolder, None) => self.list_typed(&input),
            (Purpose::Plugin { plugin, question, form }, None) => {
                self.finish_plugin_prompt(plugin, question, &form, input)
            }
            (_, None) if input.is_empty() => Vec::new(),
            (Purpose::SelectEnvironment { file, .. }, None) => {
                self.use_environment(file, Some(input))
            }
            (Purpose::OpenFile, None) => self.open_typed(&input),
            (Purpose::SaveAs { file }, None) => self.save_as_typed(file, &input),
            (Purpose::Commit { file }, None) => self.commit(file, &input),
            (Purpose::Elsewhere(own), None) => self.go_elsewhere(&own, &input),
            (Purpose::Branch(own), None) if !own.needs_choice() => self.name_branch(&own, &input),
            (Purpose::Target { kind, paths }, None) => self.send_files(kind, paths, &input),
            (Purpose::MakeFolder, None) => self.make_folder(&input),
            (Purpose::TrustFolder, None) => self.trust_typed(&input),
            (Purpose::Line { file }, None) => {
                self.go_to_line(file, &input);
                Vec::new()
            }
            (Purpose::Rename { here, old }, None) => self.rename(here, old, input),
            (Purpose::InstallPlugin, None) => self.install_unknown(&input),
            (Purpose::LoadPlugin, None) => self.load_plugin(&input),
            (purpose, None | Some(Goal::Name | Goal::Remote)) => {
                let kind = match purpose {
                    Purpose::RunCommand => "command",
                    Purpose::OpenInProject(_) => "file",
                    Purpose::SwitchFile => "open file",
                    Purpose::SelectTheme => "theme",
                    Purpose::SelectModeLine => "mode line",
                    Purpose::SelectKeys => "key table",
                    Purpose::Act { .. } => "action",
                    Purpose::Visit(places) => places.noun,
                    Purpose::Elsewhere(_) => "remote",
                    Purpose::Branch(_) => "branch",
                    Purpose::Stash(_) => "stash",
                    _ => "plugin",
                };
                self.message = format!("No {kind} matches {input}");
                Vec::new()
            }
        }
    }
}

/// Returns the completion for a plugin that draws a part of the window, or for the look without one.
fn choice_of<T>(
    look: Option<&PluginFile<T>>,
    plain: &str,
    goal: fn(Option<String>) -> Goal,
) -> Choice {
    Choice {
        name: look.map_or(PLAIN, |look| &look.id).into(),
        detail: String::new(),
        help: look.map_or(plain, |look| &look.name).into(),
        goal: goal(look.map(|look| look.id.clone())),
    }
}

const fn kind(kind: ActionKind) -> &'static str {
    match kind {
        ActionKind::Fix => "fix",
        ActionKind::Rewrite => "rewrite",
        ActionKind::Extract => "extract",
        ActionKind::Inline => "inline",
        ActionKind::Refactor => "refactor",
        ActionKind::Source => "file",
    }
}

/// Whether a text contains each word of an input, in lowercase or uppercase.
fn has_words(text: &str, input: &str) -> bool {
    let text = text.to_lowercase();
    input.to_lowercase().split_whitespace().all(|word| text.contains(word))
}

/// Returns the cell where the details start in a list of completions, and each detail with its
/// description, padded so that the descriptions align.
fn described(choices: &[Choice]) -> (usize, Vec<String>) {
    let longest = |part: fn(&Choice) -> &str| {
        choices.iter().map(|choice| length(part(choice))).max().unwrap_or_default()
    };
    let (name, detail) = (longest(|choice| &choice.name), longest(|choice| &choice.detail));
    let about = |choice: &Choice| {
        let gap = if detail == 0 { 0 } else { detail + 2 - length(&choice.detail) };
        format!("{}{:gap$}{}", choice.detail, "", choice.help).trim_end().to_owned()
    };
    (name + 2, choices.iter().map(about).collect())
}

/// Returns the common prefix of two strings.
fn start<'a>(one: &'a str, other: &str) -> &'a str {
    let same = one.chars().zip(other.chars()).take_while(|(one, other)| one == other);
    &one[..same.map(|(letter, _)| letter.len_utf8()).sum()]
}
