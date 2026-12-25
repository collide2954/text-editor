mod completion;
mod definition;
mod description;
mod dired;
mod files;
mod links;
mod plugins;
mod preview;
mod prompts;
mod questions;
mod rename;
mod save;
mod testing;
mod work;

use std::collections::{HashMap, VecDeque};

use text_editor_protocol::{
    Answer, Call, Event, FileId, PluginVersion, Problem, Reply, Request, Step, TerminalId,
};
use text_editor_text::{Change, Document, Motion, Place, Selection, Selections, Side, Text};

use crate::command::{Command, DEFAULT_KEYS, LISTING_KEYS, NAME_KEYS};
use crate::completion::{List, Places};
use crate::documentation::Documentation;
use crate::file::{File, Kept};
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
use dired::Reading;
use preview::Preview;
pub use prompts::Prompt;
use prompts::Purpose;
use rename::Renaming;
use save::Together;
use work::{Past, Task};

/// What the window has to do for the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Send(Request),
    Copy(String),
    Paste,
    /// Offers what the mouse has selected for a middle click in any program.
    OfferSelection(String),
    Quit,
    /// Calls [`Editor::give_up`] with the number of a call after a while.
    Limit(u64),
    /// Goes to the thread with the plugins.
    Plugins(PluginJob),
    /// Keeps the last command of `M-x` for the next start.
    Remember(Command),
}

/// Whether the host has to look at the files once the keys go to one, because the user can have
/// worked with Git in the terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Look {
    #[default]
    Done,
    Due,
}

/// A text to read that covers the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cover {
    Help,
    Completions,
    Preview,
}

/// What happens with a file after the host has opened it.
#[derive(Clone, Debug)]
enum Opening {
    Show,
    Definition {
        here: Here,
        position: usize,
    },
    Link(Place),
    Rename {
        path: String,
        change: Change,
        old: String,
    },
    /// An open file has moved here.
    Moved {
        file: FileId,
    },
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
    Folder(Reading),
    Standings {
        listing: String,
    },
    Preview {
        path: String,
    },
    Plan(Task),
    Work {
        task: Task,
        steps: Vec<Step>,
    },
    TakeBack {
        work: u64,
    },
    Save {
        file: FileId,
        revision: u64,
    },
    Format {
        file: FileId,
        revision: u64,
        text: Text,
        /// The step of the history that corrected the imports.
        step: Option<usize>,
    },
    Stage {
        name: String,
    },
    Commit,
    Terminal,
    Program,
    Test {
        file: FileId,
        command: Command,
    },
    /// The line and the column that a link of the terminal names.
    Link(Place),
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
    /// The keys that go first in a listing.
    listing_keys: HashMap<Vec<Key>, Command>,
    /// The keys that go first in a listing with names that change.
    name_keys: HashMap<Vec<Key>, Command>,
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
    /// The commands of `M-x`, with the last one first.
    recent: Vec<Command>,
    asking: VecDeque<Question>,
    /// The last question that was on the screen.
    seen: Option<Question>,
    /// The questions with a no. They do not come again.
    refused: Vec<Question>,
    /// The command that needs a yes to a question, and runs again after it.
    after_yes: Option<(Question, Command)>,
    /// The active plugins, once they are known.
    plugins: Option<Vec<PluginVersion>>,
    /// The plugins that are on their way.
    downloading: Vec<String>,
    /// The path of what was opened during a prompt. It shows when the prompt is gone.
    late: Option<String>,
    list: Option<List>,
    asked: Option<Asked>,
    places: Option<Places>,
    title: Option<(Here, String)>,
    terminal: Option<Terminal>,
    help: Option<Documentation>,
    /// The choices of the last prompt that showed them all.
    completions: Option<Documentation>,
    preview: Option<Preview>,
    cover: Option<Cover>,
    /// The work on files that is done, with the last one at the end.
    past: Vec<Past>,
    /// The keys go to the pane below the file.
    in_pane: bool,
    look: Look,
    /// Why the host is gone, once it is.
    ended: Option<String>,
    /// The last pane, until the next key.
    leaving: Option<Pane>,
    tracker: Tracker,
    /// The rows and cells of the window for the file and the terminal.
    size: (usize, usize),
}

impl Default for Editor {
    fn default() -> Self {
        let read = |list: &[(&str, Command)]| {
            let list = list.iter().filter_map(|(keys, command)| {
                let keys = keys.split(' ').map(str::parse).collect::<Result<_, _>>().ok()?;
                Some((keys, *command))
            });
            list.collect()
        };
        Self {
            files: vec![File::default()],
            current: 0,
            turn: 0,
            marking: false,
            prompt: None,
            message: String::new(),
            keys: read(DEFAULT_KEYS),
            listing_keys: read(LISTING_KEYS),
            name_keys: read(NAME_KEYS),
            pending: Vec::new(),
            waiting: HashMap::new(),
            next_call: 1,
            formats: true,
            together: Together::default(),
            last_saves: Vec::new(),
            renaming: Renaming::default(),
            back: Vec::new(),
            questions: VecDeque::new(),
            recent: Vec::new(),
            asking: VecDeque::new(),
            seen: None,
            refused: Vec::new(),
            after_yes: None,
            plugins: None,
            downloading: Vec::new(),
            late: None,
            list: None,
            asked: None,
            places: None,
            title: None,
            terminal: None,
            help: None,
            completions: None,
            preview: None,
            cover: None,
            past: Vec::new(),
            in_pane: false,
            look: Look::Done,
            ended: None,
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
        let width = self.size.1;
        let documentation = self.completions_pane(height).or_else(|| {
            let covering = self.covering()?;
            covering.fit(width, height);
            Some(covering.pane(height, is_active))
        });
        let terminal = self.terminal.as_ref().filter(|_| documentation.is_none());
        let terminal = terminal.map(|terminal| TerminalPane {
            grid: terminal.grid.clone(),
            links: terminal.links.clone(),
            height,
            is_active,
        });
        let has_pane = terminal.is_some() || documentation.is_some();
        let all = rows;
        let rows = if has_pane { rest(rows) } else { rows };
        self.file_mut().fit(rows, cells, width);
        let list = self.list_pane();
        let question = self.shown_question();
        let hint = self.hint();
        let moves = self.tracker.compare(Still {
            file: self.file().id(),
            has_pane,
            has_names: list.is_some(),
            has_choices: hint.is_some(),
        });
        let wants_key = match &self.prompt {
            Some(prompt) => prompt.is_question(),
            None => !self.pending.is_empty() || self.in_documentation(),
        };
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
            is_listing: file.listing.is_some(),
            mode: file.mode(!is_active),
            bottom_cursor: self.prompt.is_some().then(|| length(&bottom)),
            bottom,
            hint,
            leaving: self.leaving.clone(),
            terminal,
            documentation,
            list,
            wants_key,
            moves,
        }
    }

    pub fn scroll(&mut self, lines: isize) {
        self.tracker.glide();
        let file = self.file_mut();
        file.view.scroll(lines, file.document.text());
    }

    /// Puts the cursor at a row and a cell of the screen.
    pub fn click(&mut self, row: usize, cell: usize, extend: bool) -> Vec<Effect> {
        let file = self.file();
        let head = file.position(row, cell);
        let anchor = if extend { file.document.selections().primary().anchor } else { head };
        self.stop_motion();
        self.message.clear();
        self.marking = false;
        self.in_pane = false;
        self.close_list();
        self.file_mut().document.select(&Selections::new(vec![Selection { anchor, head }]));
        self.leave_places();
        self.look_after_panes()
    }

    /// Ends a selection with the mouse.
    pub fn release(&self) -> Vec<Effect> {
        let document = self.document();
        if document.selections().iter().all(Selection::is_empty) {
            return Vec::new();
        }
        vec![Effect::OfferSelection(document.copy())]
    }

    /// Pastes at a row and a cell of the screen, or else into the pane. An open prompt takes the
    /// text in any case.
    pub fn paste_at(&mut self, place: Option<(usize, usize)>, text: &str) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.prompt.is_none() {
            match place {
                Some((row, cell)) => effects = self.click(row, cell, false),
                None => self.enter_pane(),
            }
        }
        effects.extend(self.paste(text));
        effects
    }

    /// Looks again when the keys have gone from the terminal to a file, whatever the way, and keeps
    /// the preview with its file.
    fn look_after_panes(&mut self) -> Vec<Effect> {
        self.note_terminal();
        let mut effects = Vec::new();
        if !self.in_pane && std::mem::take(&mut self.look) == Look::Due {
            effects = self.look();
        }
        effects.extend(self.follow_preview());
        effects
    }

    const fn note_terminal(&mut self) {
        if self.in_pane && self.cover.is_none() {
            self.look = Look::Due;
        }
    }

    /// Asks for what another program can have done, when the user comes back to the window.
    pub fn look(&mut self) -> Vec<Effect> {
        let mut effects = self.refresh();
        if self.files.iter().any(|file| file.id().is_some()) {
            effects.push(self.send(Call::Look, Waiting::Nothing));
        }
        effects
    }

    pub fn enter_pane(&mut self) {
        if self.prompt.as_ref().is_some_and(Prompt::has_pane) {
            return;
        }
        self.close_list();
        self.in_pane = self.has_pane();
        self.note_terminal();
    }

    const fn has_pane(&self) -> bool {
        self.terminal.is_some() || self.cover.is_some()
    }

    pub fn press(&mut self, key: Key) -> Vec<Effect> {
        let mut effects = self.press_one(key);
        self.leave_places();
        effects.extend(self.look_after_panes());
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
        if let Some(own) = self.own_keys() {
            if let Some(&command) = own.get(&self.pending) {
                self.pending.clear();
                return self.run(command);
            }
            if own.keys().any(|keys| keys.starts_with(&self.pending)) {
                return Vec::new();
            }
        }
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
            ([_], Some(_)) if self.in_listing() => {
                self.message = format!("{key} has no command here");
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
        if self.paste_in_prompt(&text) {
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
        let mut effects = self.receive_one(reply);
        effects.extend(self.look_after_panes());
        effects
    }

    fn receive_one(&mut self, reply: Reply) -> Vec<Effect> {
        match (self.waiting.remove(&reply.id), reply.result) {
            (Some(Waiting::Entries { revision }), result) => {
                return self.receive_entries(reply.id, revision, result);
            }
            (Some(Waiting::Import { file, revision, step }), result) => {
                return self.receive_import(file, revision, step, result);
            }
            (
                Some(Waiting::Open(Opening::Moved { file: old })),
                Ok(Answer::Opened { file, path, text }),
            ) => return self.receive_moved(old, file, path, &text),
            (Some(Waiting::Open(opening)), Ok(Answer::Opened { file, path, text })) => {
                let (index, mut effects) = self.add(file, path, &text);
                match opening {
                    Opening::Show if self.prompt.is_some() => {
                        self.late = Some(self.files[index].path().to_owned());
                    }
                    Opening::Show => self.show(index),
                    Opening::Definition { here, position } => self.jump(here, index, position, 0),
                    Opening::Link(place) => self.go_to_place(index, place),
                    Opening::Rename { change, old, .. } => {
                        effects.extend(self.name_opened(index, &change, &old));
                    }
                    Opening::Moved { .. } => {}
                }
                return effects;
            }
            (Some(Waiting::Open(Opening::Rename { path, .. })), _) => self.name_missed(&path),
            (Some(Waiting::Open(Opening::Show)), Ok(Answer::Folder(folder))) => {
                return self.show_folder(folder, None);
            }
            (Some(Waiting::Folder(reading)), result) => {
                return self.receive_folder(reading, result);
            }
            (Some(Waiting::Standings { listing }), result) => {
                self.receive_standings(&listing, result);
            }
            (Some(Waiting::Preview { path }), result) => self.receive_preview(&path, result),
            (Some(Waiting::Plan(task)), result) => return self.receive_plan(task, result),
            (Some(Waiting::Work { task, steps }), result) => {
                return self.receive_work(task, steps, result);
            }
            (Some(Waiting::TakeBack { work }), result) => {
                return self.receive_undo(work, result);
            }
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
            (Some(Waiting::Format { file, revision, text, step }), result) => {
                return self.receive_format(file, revision, &text, step, result);
            }
            (Some(Waiting::Link(place)), result) => return self.receive_link(place, result),
            (Some(Waiting::Plugins), result) => return self.receive_lacking(result),
            (Some(Waiting::GivenUp), _) => {}
            (Some(Waiting::Stage { name }), Ok(_)) => self.message = format!("Staged {name}"),
            (Some(Waiting::Commit), Ok(Answer::Committed { summary })) => {
                self.message = format!("Committed {summary}");
            }
            (Some(Waiting::Terminal), Ok(Answer::Terminal { terminal: id })) => {
                let Some(terminal) = &mut self.terminal else { return Vec::new() };
                terminal.id = Some(id);
                let has_early = !terminal.early.is_empty();
                let early = Call::Type { terminal: id, bytes: std::mem::take(&mut terminal.early) };
                let command = terminal.command.take();
                let run = command.map(|(file, words)| Call::Run { terminal: id, file, words });
                let calls = has_early.then_some(early).into_iter().chain(run);
                return calls.map(|call| self.send(call, Waiting::Nothing)).collect();
            }
            (Some(Waiting::Program), result) => return self.receive_program(result),
            (Some(Waiting::Test { file, command }), result) => {
                return self.receive_test(file, command, result);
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
    pub fn hear(&mut self, event: Event) -> Vec<Effect> {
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
                    self.files[index].kept = Kept { has_windows_line_ends, is_read_only };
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
            Event::Language { file, language } => {
                if let Some(index) = self.index(file) {
                    self.files[index].language = language;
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
                    terminal.show(grid);
                }
            }
            Event::Ended { terminal: id } => {
                // A shell can end before the answer with its number arrives.
                let is_own = |own: TerminalId| own == id;
                if self.terminal.as_ref().is_some_and(|terminal| terminal.id.is_none_or(is_own)) {
                    self.close_terminal();
                }
            }
            Event::Notice(notice) => self.message = notice,
        }
        self.look_after_panes()
    }

    fn close_terminal(&mut self) {
        let is_covered = self.cover.is_some() || self.prompt.as_ref().is_some_and(Prompt::has_pane);
        if let Some(Prompt { purpose: Purpose::EndTerminal { .. }, .. }) = self.prompt {
            self.prompt = None;
            self.show_late();
            self.ask_next();
        }
        let terminal = self.terminal.take().filter(|_| !is_covered);
        self.leaving = terminal.map(|Terminal { grid, links, .. }| {
            let height = self.pane_height();
            Pane::Terminal(TerminalPane { grid, links, height, is_active: self.in_pane })
        });
        self.in_pane &= self.cover.is_some();
        self.file_mut().follows = true;
    }

    fn open_terminal(&mut self) -> Vec<Effect> {
        self.cover = None;
        self.in_pane = true;
        self.start_terminal()
    }

    /// Starts a shell, unless one runs.
    fn start_terminal(&mut self) -> Vec<Effect> {
        if self.terminal.is_some() {
            return Vec::new();
        }
        let (rows, cells) = self.terminal_size();
        self.terminal = Some(Terminal { rows, cells, ..Terminal::default() });
        let file = self.file().id();
        vec![self.send(Call::StartTerminal { file, rows, cells }, Waiting::Terminal)]
    }

    /// Asks the host for the program in the terminal. The prompt takes the keys at once, so that none
    /// of them reaches the program.
    fn ask_for_program(&mut self) -> Vec<Effect> {
        let Some(terminal) = self.terminal.as_ref().and_then(|terminal| terminal.id) else {
            self.message = "The terminal still starts".into();
            return Vec::new();
        };
        self.ask(String::new(), Purpose::EndTerminal { program: None });
        vec![self.send(Call::Program { terminal }, Waiting::Program)]
    }

    fn receive_program(&mut self, result: Result<Answer, Problem>) -> Vec<Effect> {
        let waits = Purpose::EndTerminal { program: None };
        if self.prompt.as_ref().is_none_or(|prompt| prompt.purpose != waits) {
            return Vec::new();
        }
        self.prompt = None;
        let effects = match result {
            Ok(Answer::Program(Some(program))) => {
                let label = format!("{program} runs in the terminal. End it? (y/n) ");
                self.ask(label, Purpose::EndTerminal { program: Some(program) });
                Vec::new()
            }
            Ok(_) => self.end_terminal(),
            Err(problem) => {
                self.message = explain(&problem);
                Vec::new()
            }
        };
        self.show_late();
        self.ask_next();
        effects
    }

    /// Ends the shell. The pane goes when the host says that the shell has ended.
    fn end_terminal(&mut self) -> Vec<Effect> {
        let Some(terminal) = self.terminal.as_ref().and_then(|terminal| terminal.id) else {
            return Vec::new();
        };
        vec![self.send(Call::EndTerminal { terminal }, Waiting::Nothing)]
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
        // No answer comes for a save that runs.
        for file in &mut self.files {
            file.saving = None;
        }
        self.ended = Some(reason.to_owned());
        self.waiting.retain(|_, waiting| !waiting.is_work());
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
            Command::Dired => self.ask_for_folder(),
            Command::DiredJump => return self.list_around(),
            command if command.needs_listing() => return self.run_in_listing(command),
            Command::SwitchFile => self.ask_for_file(),
            Command::CloseFile if self.in_documentation() => self.drop_documentation(),
            Command::CloseFile if self.in_pane => return self.ask_for_program(),
            Command::CloseFile if self.is_modified() => {
                let (file, unsaved) = (self.file().id(), self.file().not_saved());
                let label = match file {
                    Some(_) => "Save it (s), drop the changes (d) or stay (n)?",
                    None => "Drop it (d) or stay (n)?",
                };
                self.ask(format!("{unsaved}. {label} "), Purpose::CloseChanged { file });
            }
            Command::CloseFile => return self.close(self.file().id()),
            Command::RunCommand => self.ask("M-x ".into(), Purpose::RunCommand),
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
            Command::OpenLink => return self.open_link(),
            Command::RunTest | Command::RunTests => return self.test(command),
            Command::Accept => return self.say_yes(),
            Command::Refuse => return self.say_no(),
            Command::InstallPlugin => self.ask("Install plugin: ".into(), Purpose::InstallPlugin),
            Command::UpdatePlugins => return self.look_for_updates(),
            Command::RestorePlugin => self.ask_for_active_plugin(),
            Command::OpenTerminal => return self.open_terminal(),
            Command::OtherPane => self.in_pane = !self.in_pane && self.has_pane(),
            Command::Undo if self.in_listing() => return self.undo_in_listing(),
            Command::Quit => match self.unsaved().or_else(|| self.running_work()) {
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
            Command::Comment => return self.toggle_comment(),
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

    /// Changes the lines of the selections to comments, or back.
    fn toggle_comment(&mut self) -> Vec<Effect> {
        self.marking = false;
        let file = self.file_mut();
        let Some(sign) = file.language.as_ref().and_then(|language| language.comment.as_ref())
        else {
            self.message = "No plugin tells how a comment starts in this file".into();
            return Vec::new();
        };
        let change = file.document.toggle_comment(sign);
        self.changed([change])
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
        if let Some(reason) = &self.ended {
            self.message.clone_from(reason);
            return Effect::Send(Request { id, call });
        }
        if !matches!(waiting, Waiting::Nothing) {
            self.waiting.insert(id, waiting);
        }
        Effect::Send(Request { id, call })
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
        Problem::NotAllowed { name, program, .. } => {
            format!("The {name} plugin may not run {program}")
        }
        Problem::NoServer => "No language server is ready for this file".into(),
        Problem::Outdated => "The text changed in the meantime".into(),
        Problem::NotText => "The file is not UTF-8 text".into(),
        Problem::BadChange => "The host refused a change. Save under a new name".into(),
        Problem::ChangedOnDisk => "The file changed on disk".into(),
        Problem::System(text) => text.clone(),
    }
}
