mod completion;
mod definition;
mod description;
mod files;
mod plugins;
mod questions;
mod rename;
mod save;

use std::collections::{HashMap, VecDeque};

use text_editor_protocol::{Answer, Call, Event, FileId, PluginVersion, Problem, Reply, Request};
use text_editor_text::{Change, Document, Motion, Selection, Selections, Side, Text};

use crate::command::{Command, DEFAULT_KEYS};
use crate::completion::{List, Places};
use crate::documentation::Documentation;
use crate::file::File;
use crate::key::{Key, Name};
use crate::moves::{Still, Tracker};
use crate::plugins::PluginJob;
use crate::question::Question;
use crate::screen::{Pane, Screen, length};
use crate::terminal::{Terminal, TerminalPane, height, pasted, rest};
use completion::Asked;
pub use definition::Here;
use definition::Revisions;
use description::LEAVE;
use rename::Renaming;
use save::Together;

/// What the window has to do for the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Send(Request),
    Copy(String),
    Paste,
    Quit,
    /// Calls [`Editor::give_up`] with the number of a call after a while.
    Limit(u64),
    /// Goes to the thread with the plugins.
    Plugins(PluginJob),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Purpose {
    OpenFile,
    SwitchFile,
    RunCommand,
    Commit { file: Option<FileId> },
    Rename { here: Here, old: String },
    InstallPlugin,
    RestorePlugin,
    Overwrite { file: FileId },
    CloseAnyway { file: Option<FileId> },
    QuitAnyway,
}

impl Purpose {
    const fn is_question(&self) -> bool {
        matches!(self, Self::Overwrite { .. } | Self::CloseAnyway { .. } | Self::QuitAnyway)
    }
}

/// A question in the line at the bottom of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub label: String,
    pub input: String,
    purpose: Purpose,
}

/// What happens with a file after the host has opened it.
#[derive(Clone, Debug)]
enum Opening {
    Show,
    Definition { here: Here, position: usize },
    Rename { path: String, change: Change, old: String },
}

#[derive(Clone, Debug)]
enum Waiting {
    Open(Opening),
    Spots {
        here: Here,
        revisions: Revisions,
    },
    Entries {
        revision: u64,
    },
    Import {
        file: FileId,
        revision: u64,
        /// The step of the history that put the entry into the text.
        step: usize,
    },
    /// The line with the type of a name.
    Title(Here),
    Documentation(Here),
    Changes {
        old: String,
        revisions: Revisions,
    },
    Save {
        file: FileId,
        revision: u64,
    },
    Format {
        file: FileId,
        revision: u64,
        text: Text,
    },
    Stage {
        name: String,
    },
    Commit,
    Terminal,
    /// The packages that the host lacks.
    Plugins,
    /// Only a failure of the call is of interest.
    Nothing,
    /// The answer comes too late, whatever it is.
    GivenUp,
}

#[derive(Debug)]
pub struct Editor {
    /// There is always one.
    files: Vec<File>,
    current: usize,
    /// How often a file was shown.
    turn: u64,
    marking: bool,
    prompt: Option<Prompt>,
    message: String,
    keys: HashMap<Vec<Key>, Command>,
    pending: Vec<Key>,
    waiting: HashMap<u64, Waiting>,
    next_call: u64,
    formats: bool,
    together: Together,
    /// The saves that the editor waits for before it quits.
    last_saves: Vec<u64>,
    renaming: Renaming,
    /// Where the user was before each jump, with the last one at the end.
    back: Vec<(FileId, usize)>,
    questions: VecDeque<Prompt>,
    asking: VecDeque<Question>,
    /// The last question that was on the screen.
    seen: Option<Question>,
    /// The questions with a no. They do not come again.
    refused: Vec<Question>,
    /// The active plugins, once they are known.
    plugins: Option<Vec<PluginVersion>>,
    /// The plugins that are on their way.
    downloading: Vec<String>,
    /// A file that was opened during a prompt. It shows when the prompt is gone.
    late: Option<FileId>,
    list: Option<List>,
    asked: Option<Asked>,
    places: Option<Places>,
    title: Option<(Here, String)>,
    terminal: Option<Terminal>,
    /// It covers the terminal.
    documentation: Option<Documentation>,
    /// The keys go to the pane below the file.
    in_pane: bool,
    /// The last pane, until the next key.
    leaving: Option<Pane>,
    tracker: Tracker,
    /// The rows and cells of the window for the file and the terminal.
    size: (usize, usize),
}

impl Default for Editor {
    fn default() -> Self {
        let keys = DEFAULT_KEYS.iter().filter_map(|(keys, command)| {
            let keys = keys.split(' ').map(str::parse).collect::<Result<_, _>>().ok()?;
            Some((keys, *command))
        });
        Self {
            files: vec![File::default()],
            current: 0,
            turn: 0,
            marking: false,
            prompt: None,
            message: String::new(),
            keys: keys.collect(),
            pending: Vec::new(),
            waiting: HashMap::new(),
            next_call: 1,
            formats: true,
            together: Together::default(),
            last_saves: Vec::new(),
            renaming: Renaming::default(),
            back: Vec::new(),
            questions: VecDeque::new(),
            asking: VecDeque::new(),
            seen: None,
            refused: Vec::new(),
            plugins: None,
            downloading: Vec::new(),
            late: None,
            list: None,
            asked: None,
            places: None,
            title: None,
            terminal: None,
            documentation: None,
            in_pane: false,
            leaving: None,
            tracker: Tracker::default(),
            size: (24, 80),
        }
    }
}

impl Editor {
    fn file(&self) -> &File {
        &self.files[self.current]
    }

    fn file_mut(&mut self) -> &mut File {
        &mut self.files[self.current]
    }

    pub fn document(&self) -> &Document {
        &self.file().document
    }

    pub const fn prompt(&self) -> Option<&Prompt> {
        self.prompt.as_ref()
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn is_modified(&self) -> bool {
        self.file().is_modified()
    }

    /// The last part of the path of the open file.
    pub fn name(&self) -> &str {
        self.file().name()
    }

    /// The keys of a chord that is not complete yet.
    pub fn pending(&self) -> String {
        shown(&self.pending)
    }

    /// Lets the text glide and the panes slide, or not.
    pub const fn set_motion(&mut self, is_on: bool) {
        self.tracker.is_on = is_on;
    }

    /// Shows the final state of all that moves.
    fn stop_motion(&mut self) {
        self.tracker.stop();
        self.leaving = None;
    }

    /// Takes the size of the window. A terminal is as wide as the window.
    pub fn set_size(&mut self, rows: usize, cells: usize) -> Vec<Effect> {
        self.size = (rows, cells);
        let (rows, cells) = self.terminal_size();
        let Some(terminal) = &mut self.terminal else { return Vec::new() };
        let old = (terminal.rows, terminal.cells);
        (terminal.rows, terminal.cells) = (rows, cells);
        match terminal.id {
            Some(terminal) if old != (rows, cells) => {
                vec![self.send(Call::Resize { terminal, rows, cells }, Waiting::Nothing)]
            }
            _ => Vec::new(),
        }
    }

    fn terminal_size(&self) -> (u16, u16) {
        let number = |count| u16::try_from(count).unwrap_or(u16::MAX);
        (number(height(self.size.0)), number(self.size.1))
    }

    fn pane_height(&self) -> usize {
        height(self.size.0)
    }

    /// What a window with this many rows and cells of text shows.
    pub fn screen(&mut self, rows: usize, cells: usize) -> Screen {
        let (height, is_active) = (height(rows), self.in_pane);
        let documentation = self.documentation.as_mut().map(|documentation| {
            documentation.fit(self.size.1, height);
            documentation.pane(height, is_active)
        });
        let terminal = self.terminal.as_ref().filter(|_| documentation.is_none());
        let terminal = terminal.map(|terminal| TerminalPane {
            grid: terminal.grid.clone(),
            height,
            is_active,
        });
        let has_pane = terminal.is_some() || documentation.is_some();
        let all = rows;
        let rows = if has_pane { rest(rows) } else { rows };
        let file = &mut self.files[self.current];
        file.follows |= (file.view.rows, file.view.cells) != (rows, cells);
        (file.view.rows, file.view.cells) = (rows.max(1), cells.max(1));
        if std::mem::take(&mut file.follows) {
            file.view.follow(&file.document);
        }
        let list = self.list_pane();
        let question = self.shown_question();
        let choices = self.shown_choices();
        let moves = self.tracker.compare(Still {
            file: self.file().id(),
            has_pane,
            has_names: list.is_some(),
            has_choices: !choices.is_empty(),
        });
        let file = self.file();
        let lines = file.view.lines();
        let around = moves.text.map_or(0, |_| all);
        let bottom = match &self.prompt {
            Some(prompt) => format!("{}{}", prompt.label, prompt.input),
            None if !self.pending.is_empty() => format!("{}-", self.pending()),
            None if self.message.is_empty() => {
                let title = || self.title_here().unwrap_or_default().to_owned();
                question.or_else(|| file.fault_here()).unwrap_or_else(title)
            }
            None => self.message.clone(),
        };
        Screen {
            above: file.rows(lines.start.saturating_sub(around)..lines.start),
            below: file.rows(lines.end..lines.end + around),
            rows: file.rows(lines),
            mode: file.mode(!is_active),
            bottom_cursor: self.prompt.is_some().then(|| length(&bottom)),
            bottom,
            choices,
            leaving: self.leaving.clone(),
            terminal,
            documentation,
            list,
            moves,
        }
    }

    fn shown_choices(&self) -> Vec<(String, String)> {
        if let Some(Prompt { input, purpose: Purpose::SwitchFile, .. }) = &self.prompt {
            let files = self.others(input).into_iter().map(|index| &self.files[index]);
            return files.map(|file| (file.label().to_owned(), file.path().to_owned())).collect();
        }
        if let Some(Prompt { input, purpose, .. }) = &self.prompt
            && matches!(purpose, Purpose::InstallPlugin | Purpose::RestorePlugin)
        {
            return self.plugin_choices(purpose, input);
        }
        let choices = self.choices().into_iter().map(|command| {
            let keys = DEFAULT_KEYS.iter().find(|(_, bound)| *bound == command);
            (command.name().to_owned(), keys.map_or("", |(keys, _)| keys).to_owned())
        });
        choices.collect()
    }

    pub fn scroll(&mut self, lines: isize) {
        self.tracker.glide();
        let file = self.file_mut();
        file.view.scroll(lines, file.document.text());
    }

    /// Puts the cursor at a row and a cell of the screen.
    pub fn click(&mut self, row: usize, cell: usize, extend: bool) {
        let file = self.file();
        let head = file.view.position(file.document.text(), row, cell);
        let anchor = if extend { file.document.selections().primary().anchor } else { head };
        self.stop_motion();
        self.message.clear();
        self.marking = false;
        self.in_pane = false;
        self.close_list();
        self.file_mut().document.select(&Selections::new(vec![Selection { anchor, head }]));
        self.leave_places();
    }

    /// Asks for what another program can have done, when the user comes back to the window.
    pub fn look(&mut self) -> Vec<Effect> {
        if self.files.iter().all(|file| file.id().is_none()) {
            return Vec::new();
        }
        vec![self.send(Call::Look, Waiting::Nothing)]
    }

    pub fn enter_pane(&mut self) {
        self.close_list();
        self.in_pane = self.has_pane();
    }

    const fn has_pane(&self) -> bool {
        self.terminal.is_some() || self.documentation.is_some()
    }

    /// The commands that match the text in the prompt.
    pub fn choices(&self) -> Vec<Command> {
        let Some(Prompt { input, purpose: Purpose::RunCommand, .. }) = &self.prompt else {
            return Vec::new();
        };
        let mut found: Vec<_> = Command::ALL
            .iter()
            .copied()
            .filter(|command| input.split_whitespace().all(|part| command.name().contains(part)))
            .collect();
        found.sort_by_key(|command| (command.name() != input, !command.name().starts_with(input)));
        found
    }

    pub fn press(&mut self, key: Key) -> Vec<Effect> {
        let effects = self.press_one(key);
        self.leave_places();
        effects
    }

    fn press_one(&mut self, key: Key) -> Vec<Effect> {
        self.stop_motion();
        self.message.clear();
        self.last_saves.clear();
        self.file_mut().follows = true;
        if self.prompt.is_some() {
            let effects = self.press_in_prompt(key);
            self.show_late();
            self.ask_next();
            return effects;
        }
        let reads = self.in_documentation() && self.pending.is_empty();
        if reads && key == Key::character('q') {
            self.close_documentation();
            return Vec::new();
        }
        if self.in_pane && !reads && self.pending.is_empty() && !KEPT.contains(&key) {
            let arrows = self.terminal.as_ref().map(|terminal| &terminal.grid);
            let code = key.code(arrows.is_some_and(|grid| grid.has_application_arrows));
            return self.type_in(code);
        }
        self.pending.push(key);
        if let Some(&command) = self.keys.get(&self.pending) {
            self.pending.clear();
            return self.run(command);
        }
        if self.keys.keys().any(|keys| keys.starts_with(&self.pending)) {
            return Vec::new();
        }
        if let [Key { shift: true, .. }] = self.pending.as_slice()
            && let Some(&command) = self.keys.get([Key { shift: false, ..key }].as_slice())
        {
            self.pending.clear();
            return self.run_with(command, true);
        }
        let chord = std::mem::take(&mut self.pending);
        match (chord.as_slice(), key.typed()) {
            ([_], Some(_)) if self.in_documentation() => {
                self.message = LEAVE.into();
                Vec::new()
            }
            ([_], Some(character)) => {
                self.marking = false;
                let change = self.file_mut().document.insert(character.encode_utf8(&mut [0; 4]));
                let mut effects = self.changed([change]);
                effects.extend(self.complete_typed(character));
                effects
            }
            _ if chord.last() == Some(&CANCEL) => Vec::new(),
            _ => {
                self.message = format!("{} has no command", shown(&chord));
                Vec::new()
            }
        }
    }

    pub fn paste(&mut self, text: &str) -> Vec<Effect> {
        self.stop_motion();
        self.file_mut().follows = true;
        let text = text.replace("\r\n", "\n");
        if let Some(prompt) = &mut self.prompt {
            prompt.input.extend(text.lines().next());
            return Vec::new();
        }
        if self.in_documentation() {
            self.message = LEAVE.into();
            return Vec::new();
        }
        if self.in_pane {
            let grid = self.terminal.as_ref().map(|terminal| &terminal.grid);
            let has_marks = grid.is_some_and(|grid| grid.has_bracketed_paste);
            return self.type_in(pasted(&text, has_marks));
        }
        self.close_list();
        let document = &mut self.file_mut().document;
        document.end_step();
        let change = document.insert(&text);
        document.end_step();
        self.marking = false;
        self.changed([change])
    }

    pub fn receive(&mut self, reply: Reply) -> Vec<Effect> {
        match (self.waiting.remove(&reply.id), reply.result) {
            (Some(Waiting::Entries { revision }), result) => {
                return self.receive_entries(reply.id, revision, result);
            }
            (Some(Waiting::Import { file, revision, step }), result) => {
                return self.receive_import(file, revision, step, result);
            }
            (Some(Waiting::Open(opening)), Ok(Answer::Opened { file, path, text })) => {
                let (index, mut effects) = self.add(file, path, &text);
                match opening {
                    Opening::Show if self.prompt.is_some() => self.late = self.files[index].id(),
                    Opening::Show => self.show(index),
                    Opening::Definition { here, position } => self.jump(here, index, position, 0),
                    Opening::Rename { change, old, .. } => {
                        effects.extend(self.name_opened(index, &change, &old));
                    }
                }
                return effects;
            }
            (Some(Waiting::Open(Opening::Rename { path, .. })), _) => self.name_missed(&path),
            (Some(Waiting::Changes { old, revisions }), result) => {
                return self.receive_changes(&old, &revisions, result);
            }
            (Some(Waiting::Spots { here, revisions }), result) => {
                return self.receive_spots(here, &revisions, result);
            }
            (Some(Waiting::Title(here)), result) => self.receive_title(here, result),
            (Some(Waiting::Documentation(here)), result) => {
                self.receive_documentation(here, result);
            }
            (Some(Waiting::Save { file, revision }), result) => {
                let is_saved = result.is_ok();
                let mut effects = self.receive_save(file, revision, result);
                effects.extend(self.quit_after(reply.id, is_saved));
                return effects;
            }
            (Some(Waiting::Format { file, revision, text }), result) => {
                return self.receive_format(file, revision, &text, result);
            }
            (Some(Waiting::Plugins), result) => return self.receive_lacking(result),
            (Some(Waiting::GivenUp), _) => {}
            (Some(Waiting::Stage { name }), Ok(_)) => self.message = format!("Staged {name}"),
            (Some(Waiting::Commit), Ok(Answer::Committed { summary })) => {
                self.message = format!("Committed {summary}");
            }
            (Some(Waiting::Terminal), Ok(Answer::Terminal { terminal: id })) => {
                let Some(terminal) = &mut self.terminal else { return Vec::new() };
                terminal.id = Some(id);
                let early = std::mem::take(&mut terminal.early);
                if !early.is_empty() {
                    let call = Call::Type { terminal: id, bytes: early };
                    return vec![self.send(call, Waiting::Nothing)];
                }
            }
            (Some(Waiting::Terminal), Err(problem)) => {
                self.close_terminal();
                self.message = explain(&problem);
            }
            (_, Err(problem)) => self.message = explain(&problem),
            (_, Ok(_)) => {}
        }
        Vec::new()
    }

    /// Takes what the host tells by itself.
    pub fn hear(&mut self, event: Event) {
        match event {
            Event::Colors { file, edits, first, removed, lines } => {
                if let Some(index) = self.index(file) {
                    self.files[index].colors.receive(edits, first, removed, lines);
                }
            }
            Event::Faults { file, edits, faults } => {
                if let Some(index) = self.index(file) {
                    self.files[index].receive_faults(edits, faults);
                }
            }
            Event::Kept { file, has_windows_line_ends, is_read_only } => {
                if let Some(index) = self.index(file) {
                    let file = &mut self.files[index];
                    file.has_windows_line_ends = has_windows_line_ends;
                    file.is_read_only = is_read_only;
                }
            }
            Event::Branch { file, branch } => {
                if let Some(index) = self.index(file) {
                    self.files[index].branch = branch;
                }
            }
            Event::Differences { file, edits, differences } => {
                if let Some(index) = self.index(file) {
                    self.files[index].receive_differences(edits, differences);
                }
            }
            Event::Language { file, name } => {
                if let Some(index) = self.index(file) {
                    self.files[index].language = name;
                }
            }
            Event::Asks { plugin, name, program } => {
                self.raise(Question::Run { plugin, name, program });
            }
            Event::Terminal { terminal: id, grid } => {
                // The first pictures can arrive before the answer with the number.
                if let Some(terminal) = &mut self.terminal
                    && terminal.id.is_none_or(|own| own == id)
                {
                    terminal.grid = grid;
                }
            }
            Event::Ended { terminal: id } => {
                if self.terminal.as_ref().is_some_and(|terminal| terminal.id == Some(id)) {
                    self.close_terminal();
                }
            }
            Event::Notice(notice) => self.message = notice,
        }
    }

    fn close_terminal(&mut self) {
        let terminal = self.terminal.take().filter(|_| self.documentation.is_none());
        self.leaving = terminal.map(|Terminal { grid, .. }| {
            let height = self.pane_height();
            Pane::Terminal(TerminalPane { grid, height, is_active: self.in_pane })
        });
        self.in_pane &= self.documentation.is_some();
        self.file_mut().follows = true;
    }

    fn open_terminal(&mut self) -> Vec<Effect> {
        self.documentation = None;
        self.in_pane = true;
        if self.terminal.is_some() {
            return Vec::new();
        }
        let (rows, cells) = self.terminal_size();
        self.terminal = Some(Terminal { rows, cells, ..Terminal::default() });
        let file = self.file().id();
        vec![self.send(Call::StartTerminal { file, rows, cells }, Waiting::Terminal)]
    }

    fn type_in(&mut self, code: String) -> Vec<Effect> {
        let Some(terminal) = &mut self.terminal else { return Vec::new() };
        let Some(id) = terminal.id else {
            terminal.early.extend(code.into_bytes());
            return Vec::new();
        };
        let call = Call::Type { terminal: id, bytes: code.into_bytes() };
        vec![self.send(call, Waiting::Nothing)]
    }

    fn stage(&mut self) -> Vec<Effect> {
        match self.file().id() {
            _ if self.is_modified() => self.message = format!("Save {} first", self.name()),
            None => self.message = "No file is open".into(),
            Some(file) => {
                let waiting = Waiting::Stage { name: self.name().to_owned() };
                return vec![self.send(Call::Stage { file }, waiting)];
            }
        }
        Vec::new()
    }

    fn commit(&mut self, file: Option<FileId>, message: &str) -> Vec<Effect> {
        let Some(file) = file else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let call = Call::Commit { file, message: message.to_owned() };
        vec![self.send(call, Waiting::Commit)]
    }

    fn ask_next(&mut self) {
        if self.prompt.is_none() {
            self.prompt = self.questions.pop_front();
        }
    }

    fn next_fault(&mut self) {
        match self.file().next_fault() {
            Some(cursor) => {
                self.tracker.glide();
                self.file_mut().document.select(&Selections::new(vec![cursor]));
            }
            None => self.message = "Nothing is wrong".into(),
        }
    }

    pub fn disconnect(&mut self, reason: &str) {
        self.last_saves.clear();
        reason.clone_into(&mut self.message);
    }

    pub fn run(&mut self, command: Command) -> Vec<Effect> {
        self.run_with(command, false)
    }

    fn run_with(&mut self, command: Command, extend: bool) -> Vec<Effect> {
        if self.in_documentation()
            && let Some(effects) = self.read(command)
        {
            return effects;
        }
        if let Some(effects) = self.run_in_list(command, extend) {
            return effects;
        }
        if !command.is_deletion() {
            self.close_list();
        }
        let motion = match command {
            Command::Left => Motion::Left,
            Command::Right => Motion::Right,
            Command::Up => Motion::Up,
            Command::Down => Motion::Down,
            Command::WordLeft => Motion::WordLeft,
            Command::WordRight => Motion::WordRight,
            Command::StartOfLine => Motion::LineStart,
            Command::EndOfLine => Motion::LineEnd,
            Command::PageUp => Motion::LinesUp(self.page()),
            Command::PageDown => Motion::LinesDown(self.page()),
            Command::StartOfFile => Motion::Start,
            Command::EndOfFile => Motion::End,
            _ => return self.run_other(command),
        };
        if command.is_scroll() {
            self.tracker.glide();
        }
        let extend = extend || self.marking;
        self.file_mut().document.move_to(motion, extend);
        Vec::new()
    }

    fn page(&self) -> usize {
        self.file().view.rows.saturating_sub(2).max(1)
    }

    fn run_other(&mut self, command: Command) -> Vec<Effect> {
        match command {
            Command::OpenFile => self.ask("Open file: ".into(), Purpose::OpenFile),
            Command::SwitchFile => self.ask_for_file(),
            Command::CloseFile if self.is_modified() => {
                let unsaved = self.file().not_saved();
                let label = format!("{unsaved}. Close it anyway? (y/n) ");
                self.ask(label, Purpose::CloseAnyway { file: self.file().id() });
            }
            Command::CloseFile => return self.close(self.file().id()),
            Command::RunCommand => self.ask("Command: ".into(), Purpose::RunCommand),
            Command::Save => match self.file().id() {
                Some(file) => return self.save(file),
                None => self.message = "No file is open".into(),
            },
            Command::SaveAll => return self.save_all(),
            Command::StageFile => return self.stage(),
            Command::Commit => {
                let file = self.file().id();
                self.ask("Commit message: ".into(), Purpose::Commit { file });
            }
            Command::Accept => return self.say_yes(),
            Command::Refuse => return self.say_no(),
            Command::InstallPlugin => self.ask("Install plugin: ".into(), Purpose::InstallPlugin),
            Command::UpdatePlugins => return self.look_for_updates(),
            Command::RestorePlugin => self.ask_for_active_plugin(),
            Command::OpenTerminal => return self.open_terminal(),
            Command::OtherPane => self.in_pane = !self.in_pane && self.has_pane(),
            Command::Quit => match self.unsaved() {
                Some(unsaved) => {
                    self.ask(format!("{unsaved}. Quit anyway? (y/n) "), Purpose::QuitAnyway);
                }
                None => return vec![Effect::Quit],
            },
            Command::Cancel => {
                self.marking = false;
                self.places = None;
                let file = self.file_mut();
                let cursor = Selection::cursor(file.cursor());
                file.document.select(&Selections::new(vec![cursor]));
            }
            Command::SetMark => {
                self.marking = true;
                let document = &mut self.file_mut().document;
                let cursors = document.selections().iter();
                let cursors = cursors.map(|selection| Selection::cursor(selection.head)).collect();
                document.select(&Selections::new(cursors));
            }
            Command::SelectAll => {
                let document = &mut self.file_mut().document;
                let all = Selection { anchor: 0, head: document.text().len() };
                document.select(&Selections::new(vec![all]));
            }
            Command::Define => return self.define(),
            Command::Describe => return self.ask_for_documentation(),
            Command::Rename => self.ask_for_name(),
            Command::GoBack => self.go_back(),
            Command::NextFault => self.next_fault(),
            Command::CursorAbove => self.add_cursor(true),
            Command::CursorBelow => self.add_cursor(false),
            Command::Copy => {
                self.marking = false;
                return vec![Effect::Copy(self.document().copy())];
            }
            Command::Paste => return vec![Effect::Paste],
            _ => return self.edit(command),
        }
        Vec::new()
    }

    fn edit(&mut self, command: Command) -> Vec<Effect> {
        self.marking = false;
        let document = &mut self.file_mut().document;
        let change = match command {
            Command::Cut | Command::CutToEndOfLine => {
                let (text, change) =
                    if command == Command::Cut { document.cut() } else { document.kill_line() };
                let mut effects = self.changed([change]);
                if !text.is_empty() {
                    effects.push(Effect::Copy(text));
                }
                return effects;
            }
            Command::Undo => {
                let changes = document.undo();
                self.places = None;
                return self.changed(changes);
            }
            Command::Redo => {
                let changes = document.redo();
                self.places = None;
                return self.changed(changes);
            }
            Command::DeleteLeft => document.delete_backward(),
            Command::DeleteRight => document.delete_forward(),
            Command::DeleteWordLeft => document.delete_word_backward(),
            Command::DeleteWordRight => document.delete_word_forward(),
            Command::Indent => document.insert("    "),
            _ => document.insert("\n"),
        };
        let mut effects = self.changed([change]);
        if command.is_deletion() {
            effects.extend(self.complete(false));
        }
        effects
    }

    fn add_cursor(&mut self, above: bool) {
        let document = &mut self.file_mut().document;
        let mut moved = document.clone();
        moved.move_to(if above { Motion::Up } else { Motion::Down }, false);
        let all = document.selections().iter().chain(moved.selections().iter()).collect();
        document.select(&Selections::new(all));
    }

    fn changed(&mut self, changes: impl IntoIterator<Item = Change>) -> Vec<Effect> {
        self.changed_in(self.current, changes)
    }

    fn changed_in(
        &mut self,
        index: usize,
        changes: impl IntoIterator<Item = Change>,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        for change in changes.into_iter().filter(|change| !change.is_empty()) {
            self.files[index].follow(&change);
            if index == self.current {
                self.follow(&change);
            }
            if let Some(file) = self.files[index].id() {
                for (_, position) in self.back.iter_mut().filter(|(place, _)| *place == file) {
                    *position = change.map(*position, Side::After);
                }
                effects.push(self.send(Call::Edit { file, change }, Waiting::Nothing));
            }
        }
        effects
    }

    /// Moves what belongs to the text at the cursor with a change.
    fn follow(&mut self, change: &Change) {
        if let Some(list) = &mut self.list {
            list.follow(change);
        }
        if let Some(asked) = &mut self.asked {
            asked.start = change.map(asked.start, Side::Before);
        }
        if let Some(places) = &mut self.places {
            places.follow(change);
        }
    }

    /// Makes a change that comes from the host, and not from the keys.
    fn change(&mut self, index: usize, change: &Change, joins: Option<usize>) -> Vec<Effect> {
        let file = &mut self.files[index];
        let old = file.view.still_line(&file.document);
        let old_line = file.document.text().place(old).line;
        let change = file.document.change(change, joins);
        let new_line = file.document.text().place(change.map(old, Side::After)).line;
        file.view.top = (file.view.top + new_line).saturating_sub(old_line);
        self.changed_in(index, [change])
    }

    fn send(&mut self, call: Call, waiting: Waiting) -> Effect {
        let id = self.next_call;
        self.next_call += 1;
        if !matches!(waiting, Waiting::Nothing) {
            self.waiting.insert(id, waiting);
        }
        Effect::Send(Request { id, call })
    }

    fn ask(&mut self, label: String, purpose: Purpose) {
        self.prompt = Some(Prompt { label, input: String::new(), purpose });
    }

    fn press_in_prompt(&mut self, key: Key) -> Vec<Effect> {
        let Some(mut prompt) = self.prompt.take() else { return Vec::new() };
        if key == CANCEL || key.name == Name::Escape {
            return Vec::new();
        }
        if prompt.purpose.is_question() {
            return match (key.typed(), prompt.purpose.clone()) {
                (Some('y'), Purpose::Overwrite { file }) => self.write(file, true),
                (Some('y'), Purpose::CloseAnyway { file }) => self.close(file),
                (Some('y'), _) => self.quit(),
                (Some('n'), _) => Vec::new(),
                _ => {
                    self.prompt = Some(prompt);
                    Vec::new()
                }
            };
        }
        match (key.name, key.typed()) {
            (Name::Enter, _) => {
                self.prompt = Some(prompt);
                return self.finish_prompt();
            }
            (Name::Backspace, _) => {
                prompt.input.pop();
            }
            (_, Some(character)) => prompt.input.push(character),
            (Name::Character('y'), None) if key.control => {
                self.prompt = Some(prompt);
                return vec![Effect::Paste];
            }
            _ => {}
        }
        self.prompt = Some(prompt);
        Vec::new()
    }

    fn finish_prompt(&mut self) -> Vec<Effect> {
        let choice = self.choices().first().copied();
        let Some(prompt) = self.prompt.take() else { return Vec::new() };
        match (prompt.purpose, choice) {
            (Purpose::OpenFile, _) if !prompt.input.is_empty() => {
                self.in_pane = false;
                self.open(&prompt.input)
            }
            (Purpose::SwitchFile, _) => {
                match self.others(&prompt.input).first() {
                    Some(&index) => {
                        self.in_pane = false;
                        self.show(index);
                    }
                    None => self.message = format!("No open file matches {}", prompt.input),
                }
                Vec::new()
            }
            (Purpose::Commit { file }, _) if !prompt.input.is_empty() => {
                self.commit(file, &prompt.input)
            }
            (Purpose::Rename { here, old }, _) if !prompt.input.is_empty() => {
                self.rename(here, old, prompt.input)
            }
            (purpose @ (Purpose::InstallPlugin | Purpose::RestorePlugin), _)
                if !prompt.input.is_empty() =>
            {
                self.choose_plugin(&purpose, &prompt.input)
            }
            (Purpose::RunCommand, Some(command)) => self.run(command),
            (Purpose::RunCommand, None) => {
                self.message = format!("No command matches {}", prompt.input);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

/// The keys that the editor keeps while the user types in a terminal.
const KEPT: [Key; 3] = [
    Key { control: true, ..Key::character('x') },
    Key { alt: true, ..Key::character('x') },
    Key { control: true, shift: true, ..Key::character('v') },
];

const CANCEL: Key = Key { control: true, alt: false, shift: false, name: Name::Character('g') };

fn shown(keys: &[Key]) -> String {
    keys.iter().map(Key::to_string).collect::<Vec<_>>().join(" ")
}

fn explain(problem: &Problem) -> String {
    match problem {
        Problem::Version { host } => format!("The host speaks version {host} of the protocol"),
        Problem::NoHello => "The host expects a greeting first".into(),
        Problem::UnknownFile => "The host does not know this file".into(),
        Problem::UnknownTerminal => "The host does not know this terminal".into(),
        Problem::UnknownPlugin => "The host does not know this plugin".into(),
        Problem::NoServer => "No language server is ready for this file".into(),
        Problem::Outdated => "The text changed in the meantime".into(),
        Problem::NotText => "The file is not UTF-8 text".into(),
        Problem::BadChange => "The host refused a change. Save under a new name".into(),
        Problem::ChangedOnDisk => "The file changed on disk".into(),
        Problem::System(text) => text.clone(),
    }
}
