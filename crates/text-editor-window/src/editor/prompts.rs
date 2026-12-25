use text_editor_protocol::FileId;

use super::files::Buffer;
use super::work::{Kind, Task};
use super::{CANCEL, Editor, Effect, Here};
use crate::command::{Command, DEFAULT_KEYS, LISTING_KEYS};
use crate::documentation::{Documentation, DocumentationPane};
use crate::key::{Key, Name};
use crate::mode::{self, ModeLine};
use crate::screen::{Hint, Pane, cut, length};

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
    CloseChanged {
        file: Option<FileId>,
    },
    /// The program is not known until the host has answered, and no letter counts before.
    EndTerminal {
        program: Option<String>,
    },
    QuitAnyway,
    /// Where files go.
    Target {
        kind: Kind,
        paths: Vec<String>,
    },
    MakeFolder,
    /// The work is not known until the host has a plan, and no letter counts before.
    Work {
        task: Option<Task>,
    },
    TakeBack {
        work: u64,
    },
    SignOut,
}

impl Purpose {
    const fn is_question(&self) -> bool {
        matches!(
            self,
            Self::Overwrite { .. }
                | Self::CloseChanged { .. }
                | Self::EndTerminal { .. }
                | Self::QuitAnyway
                | Self::Work { .. }
                | Self::TakeBack { .. }
                | Self::SignOut
        )
    }
}

/// What the user writes in the line at the bottom of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub label: String,
    pub input: String,
    pub(super) purpose: Purpose,
    /// The place of the choice that RET takes.
    chosen: usize,
    /// The first row of the pane with all choices, if it is open.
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

    /// Goes back to the best choice after a change of the text.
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

/// Something that a prompt offers.
#[derive(Clone, Debug)]
struct Choice {
    name: String,
    /// The keys of a command, or what tells a file from another one with its name.
    detail: String,
    help: String,
    goal: Goal,
}

impl Editor {
    pub(super) fn ask(&mut self, label: String, purpose: Purpose) {
        self.prompt = Some(Prompt::new(label, String::new(), purpose));
    }

    /// Asks the next question that waits, unless there is a prompt.
    pub(super) fn ask_next(&mut self) {
        if self.prompt.is_none() {
            self.prompt = self.questions.pop_front();
        }
    }

    /// The commands that match the text in the prompt, with the best one first, and the last used
    /// one first among equals.
    pub fn choices(&self) -> Vec<Command> {
        let Some(Prompt { input, purpose: Purpose::RunCommand, .. }) = &self.prompt else {
            return Vec::new();
        };
        let mut found: Vec<_> = Command::ALL
            .iter()
            .copied()
            .filter(|command| input.split_whitespace().all(|part| command.name().contains(part)))
            .collect();
        found.sort_by_key(|command| {
            let name = command.name();
            let age = self.recent.iter().position(|recent| recent == command);
            (name != input, !name.starts_with(input), age.unwrap_or(usize::MAX))
        });
        found
    }

    /// Takes the names of the commands that the user ran with `M-x`, with the last one first.
    pub fn set_recent(&mut self, names: &[String]) {
        let command = |name: &String| Command::ALL.iter().find(|command| command.name() == name);
        self.recent = names.iter().filter_map(command).copied().collect();
    }

    /// All that the prompt offers, in an order that stays while the user moves through it.
    fn offered(&self) -> Vec<Choice> {
        let Some(Prompt { input, purpose, .. }) = &self.prompt else { return Vec::new() };
        match purpose {
            Purpose::RunCommand => {
                let choice = |command: Command| {
                    let mut keys = DEFAULT_KEYS.iter().chain(LISTING_KEYS);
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

    /// What the prompt offers, each with a detail such as its keys. The first one is what RET takes.
    pub fn offers(&self) -> Vec<(String, String)> {
        let mut choices = self.offered();
        let chosen = self.prompt.as_ref().map_or(0, |prompt| prompt.chosen);
        if chosen < choices.len() {
            choices.rotate_left(chosen);
        }
        choices.into_iter().map(|choice| (choice.name, choice.detail)).collect()
    }

    /// The choice that RET takes, for the line at the bottom.
    pub(super) fn hint(&self) -> Option<Hint> {
        let prompt = self.prompt.as_ref()?;
        let choices = self.offered();
        let choice = choices.get(prompt.chosen)?;
        let rest = choice.name.strip_prefix(&prompt.input).map(str::to_owned);
        let is_path = matches!(choice.goal, Goal::Buffer(_));
        let parts = [choice.detail.as_str(), choice.help.as_str()];
        // The detail of a file is its path again.
        let parts = parts.into_iter().skip(usize::from(is_path)).filter(|part| !part.is_empty());
        Some(Hint {
            rest: rest.unwrap_or_else(|| format!(" \u{2192} {}", choice.name)),
            about: parts.collect::<Vec<_>>().join("   "),
            is_path,
            place: prompt.chosen + 1,
            count: choices.len(),
            has_pane: prompt.has_pane(),
        })
    }

    /// The pane with all choices, if it is open.
    pub(super) fn completions_pane(&self, height: usize) -> Option<DocumentationPane> {
        let prompt = self.prompt.as_ref()?;
        let choices = self.offered();
        let top = prompt.top?.min(choices.len().saturating_sub(height));
        let (detail_cell, details) = described(&choices);
        let room = self.size.1.saturating_sub(detail_cell);
        let shown = choices.iter().skip(top).take(height);
        Some(DocumentationPane {
            lines: shown.map(|choice| choice.name.clone()).collect(),
            details: details.iter().skip(top).take(height).map(|text| cut(text, room)).collect(),
            detail_cell,
            chosen: prompt.chosen.checked_sub(top).filter(|row| *row < height),
            height,
            mode: ModeLine {
                part: mode::part(top, height, choices.len()),
                ..Documentation::completions(String::new()).mode()
            },
        })
    }

    /// Goes to the next choice or to the one before, and around at the ends.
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

    /// Writes the letters that all choices have in common, or else opens the pane with them.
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

    /// Writes the name of the only choice, or its path if other files have the same name.
    fn complete_to(&mut self, only: &Choice) {
        let path = match only.goal {
            Goal::Buffer(buffer) => self.about(buffer).to_owned(),
            _ => String::new(),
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

    /// Closes the pane with the choices of a prompt that has ended. Its text stays as a buffer.
    fn close_completions(&mut self, pane: Option<DocumentationPane>) {
        let Some(pane) = pane else { return };
        self.file_mut().follows = true;
        if !self.has_pane() {
            self.leaving = Some(Pane::Documentation(pane));
        }
    }

    /// The text of all choices, if their pane is open.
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
        self.completions = Some(Documentation::completions(text));
    }

    /// Hands a key to the prompt, and closes the pane with its choices when it ends.
    pub(super) fn press_in_prompt(&mut self, key: Key) -> Vec<Effect> {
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

    /// Puts the first line of a pasted text into the prompt, if there is one.
    pub(super) fn paste_in_prompt(&mut self, text: &str) -> bool {
        let Some(prompt) = &mut self.prompt else { return false };
        if !prompt.purpose.is_question() {
            prompt.input.extend(text.lines().next());
            prompt.start_again();
        }
        true
    }

    /// Takes a letter as the answer to a question of a command that the user has run.
    fn answer(&mut self, key: Key) -> Vec<Effect> {
        let Some(prompt) = self.prompt.take() else { return Vec::new() };
        match (key.typed(), &prompt.purpose) {
            (Some('y'), Purpose::Overwrite { file }) => return self.write(*file, true),
            (Some('y'), Purpose::QuitAnyway) => return self.quit(),
            (Some('y'), Purpose::SignOut) => return self.sign_out(),
            (Some('y'), Purpose::EndTerminal { program: Some(_) }) => return self.end_terminal(),
            (Some('s'), Purpose::CloseChanged { file: Some(file) }) => {
                return self.save_and_close(*file);
            }
            (Some('d'), Purpose::CloseChanged { file }) => return self.close(*file),
            (Some('y'), Purpose::Work { task: Some(task) }) => return self.start(task.clone()),
            (Some('y'), Purpose::TakeBack { work }) => return self.take_back(*work),
            (Some('n'), Purpose::EndTerminal { program: None }) => {}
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

    /// Leaves all as it was before a question. A file that was to close after a save stays open.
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
            (Purpose::Commit { file }, None) => self.commit(file, &input),
            (Purpose::Target { kind, paths }, None) => self.send_files(kind, paths, &input),
            (Purpose::MakeFolder, None) => self.make_folder(&input),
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

/// The cell in which the details of some choices start in a list, and each detail in its column
/// with the description after it.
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

/// The start that two texts have in common.
fn start<'a>(one: &'a str, other: &str) -> &'a str {
    let same = one.chars().zip(other.chars()).take_while(|(one, other)| one == other);
    &one[..same.map(|(letter, _)| letter.len_utf8()).sum()]
}
