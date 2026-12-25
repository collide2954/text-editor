use text_editor_plugin::is_id;
use text_editor_protocol::FileId;

use super::files::Buffer;
use super::search::Search;
use super::work::{Kind, Task};
use super::{CANCEL, Editor, Effect, Here};
use crate::command::{Command, DEFAULT_KEYS, LISTING_KEYS, TERMINAL_KEYS};
use crate::documentation::{Documentation, DocumentationPane};
use crate::key::{Key, Name};
use crate::mode::{self, ModeLine};
use crate::screen::{Hint, Pane, Row, cut, length};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Purpose {
    OpenFile,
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
    InstallPlugin,
    RestorePlugin,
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
    /// A line in a file, or in a document without an ID, such as a listing or the one in the pane.
    Line {
        file: Option<FileId>,
    },
    Search(Box<Search>),
    /// `task` is `None` until the host sends the plan, and until then `y` is ignored.
    Work {
        task: Option<Task>,
    },
    TakeBack {
        work: u64,
    },
}

impl Purpose {
    const fn is_question(&self) -> bool {
        matches!(
            self,
            Self::Overwrite { .. }
                | Self::OverwriteOther { .. }
                | Self::Revert { .. }
                | Self::CloseChanged { .. }
                | Self::EndTerminal { .. }
                | Self::QuitAnyway
                | Self::QuitWithProgram { .. }
                | Self::Work { .. }
                | Self::TakeBack { .. }
        )
    }

    /// Whether this is a question that the host has yet to complete.
    pub(super) const fn waits(&self) -> bool {
        matches!(
            self,
            Self::OverwriteOther { path: None, .. }
                | Self::EndTerminal { program: None }
                | Self::Work { task: None }
        )
    }
}

/// A prompt in the minibuffer with its input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub label: String,
    pub input: String,
    pub(super) purpose: Purpose,
    /// The index of the completion that `RET` accepts.
    chosen: usize,
    /// The first visible row of the `*Completions*` pane, if it is open.
    top: Option<usize>,
}

impl Prompt {
    pub(super) const fn new(label: String, input: String, purpose: Purpose) -> Self {
        Self { label, input, purpose, chosen: 0, top: None }
    }

    pub(super) const fn is_question(&self) -> bool {
        self.purpose.is_question()
    }

    pub(super) const fn has_pane(&self) -> bool {
        self.top.is_some()
    }

    /// Whether the prompt accepts only one of its completions. The ID of a plugin that is not in
    /// the catalog is also accepted.
    fn needs_choice(&self) -> bool {
        match self.purpose {
            Purpose::RunCommand | Purpose::SwitchFile | Purpose::RestorePlugin => true,
            Purpose::InstallPlugin => !is_id(&self.input),
            _ => false,
        }
    }

    /// Selects the best match again after a change of the input.
    fn start_again(&mut self) {
        self.chosen = 0;
        self.top = self.top.map(|_| 0);
    }
}

#[derive(Clone, Debug)]
enum Goal {
    Command(Command),
    Buffer(Buffer),
    Plugin(String),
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

    /// Opens the next prompt in the queue, unless a prompt is already open.
    pub(super) fn ask_next(&mut self) {
        if self.prompt.is_none() {
            self.prompt = self.questions.pop_front();
        }
    }

    /// Returns the commands that match the input of the prompt, with the best match first. Among
    /// equal matches, the last used command comes first. A name in Emacs matches only from its
    /// start, so that the list stays short.
    pub fn choices(&self) -> Vec<Command> {
        let Some(Prompt { input, purpose: Purpose::RunCommand, .. }) = &self.prompt else {
            return Vec::new();
        };
        let has_parts =
            |command: Command| input.split_whitespace().all(|part| command.name().contains(part));
        let is_alias = |command: Command| command.aliases(input).next().is_some();
        let all = Command::ALL.iter().copied();
        let mut found: Vec<_> =
            all.filter(|command| has_parts(*command) || is_alias(*command)).collect();
        found.sort_by_key(|command| {
            let name = command.name();
            let is_exact = name == input || command.aliases(input).any(|alias| alias == input);
            let age = self.recent.iter().position(|recent| recent == command);
            let is_part = !name.starts_with(input) && !is_alias(*command);
            (name != input, !is_exact, !name.starts_with(input), is_part, age.unwrap_or(usize::MAX))
        });
        found
    }

    /// Sets the commands that were run with `M-x`, by their names, with the latest first.
    pub fn set_recent(&mut self, names: &[String]) {
        let command = |name: &String| Command::ALL.iter().find(|command| command.name() == name);
        self.recent = names.iter().filter_map(command).copied().collect();
    }

    /// Returns the completions of the prompt. Their order does not depend on the selected one.
    fn offered(&self) -> Vec<Choice> {
        let Some(Prompt { input, purpose, .. }) = &self.prompt else { return Vec::new() };
        match purpose {
            Purpose::RunCommand => {
                let choice = |command: Command| {
                    let mut keys = DEFAULT_KEYS.iter().chain(TERMINAL_KEYS).chain(LISTING_KEYS);
                    let keys = keys.find(|(_, bound)| *bound == command);
                    Choice {
                        name: command.name().into(),
                        detail: keys.map_or("", |(keys, _)| keys).into(),
                        help: command.help().into(),
                        goal: Goal::Command(command),
                    }
                };
                self.choices().into_iter().map(choice).collect()
            }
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
            Purpose::InstallPlugin | Purpose::RestorePlugin => {
                let choice = |(name, detail): (String, String)| Choice {
                    goal: Goal::Plugin(name.clone()),
                    help: String::new(),
                    name,
                    detail,
                };
                self.plugin_choices(purpose, input).into_iter().map(choice).collect()
            }
            _ => Vec::new(),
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
    /// prompt with completions, the hint is empty and its count is 0.
    pub(super) fn hint(&self) -> Option<Hint> {
        let prompt = self.prompt.as_ref()?;
        let has_pane = prompt.has_pane();
        let choices = self.offered();
        let Some(choice) = choices.get(prompt.chosen) else {
            return prompt.needs_choice().then(|| Hint { has_pane, ..Hint::default() });
        };
        let rest = choice.name.strip_prefix(&prompt.input).map(str::to_owned);
        let is_path = matches!(choice.goal, Goal::Buffer(_));
        let parts = [choice.detail.as_str(), choice.help.as_str()];
        // The detail of a file repeats the path in `help`.
        let parts = parts.into_iter().skip(usize::from(is_path)).filter(|part| !part.is_empty());
        Some(Hint {
            rest: rest.unwrap_or_else(|| format!(" \u{2192} {}", choice.name)),
            about: parts.collect::<Vec<_>>().join("   "),
            is_path,
            place: prompt.chosen + 1,
            count: choices.len(),
            has_pane,
        })
    }

    /// Returns the `*Completions*` pane, if it is open.
    pub(super) fn completions_pane(&self, height: usize) -> Option<DocumentationPane> {
        let prompt = self.prompt.as_ref()?;
        let choices = self.offered();
        let top = prompt.top?.min(choices.len().saturating_sub(height));
        let (detail_cell, details) = described(&choices);
        let room = self.size.1.saturating_sub(detail_cell);
        let shown = choices.iter().skip(top).take(height);
        Some(DocumentationPane {
            rows: shown.map(|choice| Row::plain(&choice.name)).collect(),
            details: details.iter().skip(top).take(height).map(|text| cut(text, room)).collect(),
            detail_cell,
            chosen: prompt.chosen.checked_sub(top).filter(|row| *row < height),
            height,
            mode: ModeLine {
                part: mode::part(top, height, choices.len()),
                ..Documentation::completions("").mode()
            },
            key_help: "",
        })
    }

    /// Selects the next or the previous completion, and wraps around at the ends.
    fn choose(&mut self, forward: bool) {
        let count = self.offered().len().max(1);
        let height = self.pane_height();
        let Some(prompt) = &mut self.prompt else { return };
        prompt.chosen = (prompt.chosen + if forward { 1 } else { count - 1 }) % count;
        let first = (prompt.chosen + 1).saturating_sub(height);
        prompt.top = prompt.top.map(|top| top.clamp(first, prompt.chosen));
    }

    pub(super) fn scroll_completions(&mut self, lines: isize) {
        let last = self.offered().len().saturating_sub(self.pane_height());
        if let Some(Prompt { top: Some(top), .. }) = &mut self.prompt {
            *top = top.saturating_add_signed(lines).min(last);
        }
    }

    /// Completes the only match, or the common prefix of several matches. If the input already has
    /// that prefix, this opens the `*Completions*` pane.
    fn complete_prompt(&mut self) {
        let choices = self.offered();
        if let [only] = choices.as_slice() {
            self.complete_to(only);
            return;
        }
        let height = self.pane_height();
        let names: Vec<_> = choices.into_iter().map(|choice| choice.name).collect();
        let Some(prompt) = &mut self.prompt else { return };
        let starts = |name: &&String| name.starts_with(&prompt.input);
        let mut fitting: Vec<_> = names.iter().filter(starts).collect();
        if fitting.is_empty() {
            fitting = names.iter().collect();
        }
        let Some(first) = fitting.first() else { return };
        let common = fitting.iter().fold(first.as_str(), |common, name| start(common, name));
        if common.len() > prompt.input.len() && common.contains(&prompt.input) {
            prompt.input = common.to_owned();
            prompt.start_again();
        } else if prompt.top.is_none() {
            prompt.top = Some((prompt.chosen + 1).saturating_sub(height));
            self.file_mut().follows = true;
        }
    }

    /// Completes the name of the only match, or its path if other files have the same name.
    fn complete_to(&mut self, only: &Choice) {
        let path = match only.goal {
            // The input can be a longer name from Emacs.
            Goal::Command(_) => return self.write_in_prompt(&only.name),
            Goal::Buffer(buffer) => self.about(buffer).to_owned(),
            Goal::Plugin(_) => String::new(),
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
            prompt.start_again();
        }
    }

    /// Closes the `*Completions*` pane of a prompt that has closed. The buffer is kept.
    fn close_completions(&mut self, pane: Option<DocumentationPane>) {
        let Some(pane) = pane else { return };
        self.file_mut().follows = true;
        if !self.has_pane() {
            self.leaving = Some(Pane::Documentation(pane));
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

    /// Passes a key to the prompt, and closes the `*Completions*` pane if the prompt closes.
    pub(super) fn press_in_prompt(&mut self, key: Key) -> Vec<Effect> {
        if self.is_searching() {
            return self.press_in_search(key);
        }
        let pane = self.completions_pane(self.pane_height());
        self.keep_completions();
        let effects = self.press_in_line(key);
        if self.prompt.as_ref().is_none_or(|prompt| !prompt.has_pane()) {
            self.close_completions(pane);
        }
        effects
    }

    fn press_in_line(&mut self, key: Key) -> Vec<Effect> {
        let Some(prompt) = &mut self.prompt else { return Vec::new() };
        if key == CANCEL || key.name == Name::Escape {
            let purpose = self.prompt.take().map(|prompt| prompt.purpose);
            self.stay(purpose.as_ref());
            return Vec::new();
        }
        if prompt.purpose.is_question() {
            return self.answer(key);
        }
        match (key.name, key.typed()) {
            (Name::Enter, _) => return self.finish_prompt(),
            (Name::Tab, _) => self.complete_prompt(),
            (Name::Down | Name::Right, _) => self.choose(true),
            (Name::Up | Name::Left, _) => self.choose(false),
            (Name::Character('n'), None) if key.control => self.choose(true),
            (Name::Character('p'), None) if key.control => self.choose(false),
            (Name::Backspace, _) => {
                prompt.input.pop();
                prompt.start_again();
            }
            (_, Some(character)) => {
                prompt.input.push(character);
                prompt.start_again();
            }
            (Name::Character('y'), None) if key.control => return vec![Effect::Paste],
            _ => {}
        }
        Vec::new()
    }

    /// Inserts the first line of the pasted string into the prompt, unless the prompt is a
    /// question. Returns whether a prompt is open.
    pub(super) fn paste_in_prompt(&mut self, text: &str) -> bool {
        let Some(prompt) = &mut self.prompt else { return false };
        if !prompt.purpose.is_question() {
            prompt.input.extend(text.lines().next());
            prompt.start_again();
        }
        self.search_again();
        true
    }

    /// Handles a key as the answer to a yes or no question of a command.
    fn answer(&mut self, key: Key) -> Vec<Effect> {
        let Some(prompt) = self.prompt.take() else { return Vec::new() };
        match (key.typed(), &prompt.purpose) {
            (Some('y'), Purpose::Overwrite { file }) => return self.write(*file, true),
            (Some('y'), Purpose::OverwriteOther { file, path: Some(path) }) => {
                return self.save_as(*file, path.clone(), true);
            }
            (Some('y'), Purpose::Revert { file }) => return self.revert(*file),
            (Some('y'), Purpose::QuitAnyway) => return self.ask_about_program(),
            (Some('y'), Purpose::QuitWithProgram { program: Some(_) }) => return self.quit(),
            (Some('y'), Purpose::EndTerminal { program: Some(_) }) => return self.end_terminal(),
            (Some('s'), Purpose::CloseChanged { file: Some(file) }) => {
                return self.save_and_close(*file);
            }
            (Some('d'), Purpose::CloseChanged { file }) => return self.close(*file),
            (Some('y'), Purpose::Work { task: Some(task) }) => return self.start(task.clone()),
            (Some('y'), Purpose::TakeBack { work }) => return self.take_back(*work),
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
            (_, Purpose::Work { .. }) => self.read_plan(key),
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

    fn finish_prompt(&mut self) -> Vec<Effect> {
        let chosen = self.prompt.as_ref().map_or(0, |prompt| prompt.chosen);
        let goal = self.offered().into_iter().nth(chosen).map(|choice| choice.goal);
        let Some(Prompt { input, purpose, .. }) = self.prompt.take() else { return Vec::new() };
        match (purpose, goal) {
            (_, Some(Goal::Command(command))) => {
                self.recent.retain(|recent| *recent != command);
                self.recent.insert(0, command);
                let mut effects = vec![Effect::Remember(command)];
                effects.extend(self.run(command));
                effects
            }
            (_, Some(Goal::Buffer(buffer))) => self.go_to_buffer(buffer),
            (purpose, Some(Goal::Plugin(id))) => self.choose_plugin(&purpose, &id),
            (Purpose::ListFolder, None) => self.list_typed(&input),
            (_, None) if input.is_empty() => Vec::new(),
            (Purpose::OpenFile, None) => {
                self.in_pane = false;
                self.open(&input)
            }
            (Purpose::SaveAs { file }, None) => self.save_as_typed(file, &input),
            (Purpose::Commit { file }, None) => self.commit(file, &input),
            (Purpose::Target { kind, paths }, None) => self.send_files(kind, paths, &input),
            (Purpose::MakeFolder, None) => self.make_folder(&input),
            (Purpose::Line { file }, None) => {
                self.go_to_line(file, &input);
                Vec::new()
            }
            (Purpose::Rename { here, old }, None) => self.rename(here, old, input),
            (Purpose::InstallPlugin, None) => self.install_unknown(&input),
            (purpose, None) => {
                let kind = match purpose {
                    Purpose::RunCommand => "command",
                    Purpose::SwitchFile => "open file",
                    _ => "plugin",
                };
                self.message = format!("No {kind} matches {input}");
                Vec::new()
            }
        }
    }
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
        format!("{}{:gap$}{}", choice.detail, "", choice.help)
    };
    (name + 2, choices.iter().map(about).collect())
}

/// Returns the common prefix of two strings.
fn start<'a>(one: &'a str, other: &str) -> &'a str {
    let same = one.chars().zip(other.chars()).take_while(|(one, other)| one == other);
    &one[..same.map(|(letter, _)| letter.len_utf8()).sum()]
}
