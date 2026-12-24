use std::collections::{HashMap, VecDeque};

use text_editor_protocol::{Answer, Call, Event, Fault, FileId, Problem, Reply, Request};
use text_editor_text::{Change, Document, Motion, Selection, Selections, Side, Text};

use crate::colors::Colors;
use crate::command::{Command, DEFAULT_KEYS};
use crate::key::{Key, Name};
use crate::screen::{Screen, View, length};
use crate::terminal::{Terminal, TerminalPane, height, pasted, rest};

/// What the window has to do for the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Send(Request),
    Copy(String),
    Paste,
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Purpose {
    OpenFile,
    RunCommand,
    Commit,
    Overwrite,
    QuitAnyway,
    Allow { plugin: String },
}

impl Purpose {
    const fn is_question(&self) -> bool {
        matches!(self, Self::Overwrite | Self::QuitAnyway | Self::Allow { .. })
    }
}

/// A question in the line at the bottom of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub label: String,
    pub input: String,
    purpose: Purpose,
}

#[derive(Clone, Copy, Debug)]
enum Waiting {
    Open,
    Save {
        revision: u64,
    },
    Stage,
    Commit,
    Terminal,
    /// Only a failure of the call is of interest.
    Nothing,
}

#[derive(Clone, Debug)]
struct Host {
    file: FileId,
    path: String,
}

#[derive(Debug)]
pub struct Editor {
    document: Document,
    host: Option<Host>,
    revision: u64,
    saved: u64,
    marking: bool,
    prompt: Option<Prompt>,
    message: String,
    keys: HashMap<Vec<Key>, Command>,
    pending: Vec<Key>,
    waiting: HashMap<u64, Waiting>,
    next_call: u64,
    view: View,
    follows: bool,
    colors: Colors,
    faults: Vec<Fault>,
    /// The last changes, for faults that belong to an older text.
    changes: VecDeque<Change>,
    questions: VecDeque<Prompt>,
    terminal: Option<Terminal>,
    in_terminal: bool,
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
            document: Document::default(),
            host: None,
            revision: 0,
            saved: 0,
            marking: false,
            prompt: None,
            message: String::new(),
            keys: keys.collect(),
            pending: Vec::new(),
            waiting: HashMap::new(),
            next_call: 1,
            view: View::default(),
            follows: true,
            colors: Colors::default(),
            faults: Vec::new(),
            changes: VecDeque::new(),
            questions: VecDeque::new(),
            terminal: None,
            in_terminal: false,
            size: (24, 80),
        }
    }
}

impl Editor {
    pub const fn document(&self) -> &Document {
        &self.document
    }

    pub const fn prompt(&self) -> Option<&Prompt> {
        self.prompt.as_ref()
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub const fn is_modified(&self) -> bool {
        self.revision != self.saved
    }

    /// The last part of the path of the open file.
    pub fn name(&self) -> &str {
        let path = self.host.as_ref().map_or("", |host| &host.path);
        path.rsplit(['/', '\\']).next().unwrap_or(path)
    }

    /// The keys of a chord that is not complete yet.
    pub fn pending(&self) -> String {
        shown(&self.pending)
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

    /// What a window with this many rows and cells of text shows.
    pub fn screen(&mut self, rows: usize, cells: usize) -> Screen {
        let terminal = self.terminal.as_ref().map(|terminal| TerminalPane {
            grid: terminal.grid.clone(),
            height: height(rows),
            is_active: self.in_terminal,
        });
        let rows = if terminal.is_some() { rest(rows) } else { rows };
        self.follows |= (self.view.rows, self.view.cells) != (rows, cells);
        (self.view.rows, self.view.cells) = (rows.max(1), cells.max(1));
        if std::mem::take(&mut self.follows) {
            self.view.follow(&self.document);
        }
        let place = self.document.text().place(self.document.selections().primary().head);
        let bottom = match &self.prompt {
            Some(prompt) => format!("{}{}", prompt.label, prompt.input),
            None if !self.pending.is_empty() => format!("{}-", self.pending()),
            None if self.message.is_empty() => self.fault_here().unwrap_or_default(),
            None => self.message.clone(),
        };
        let choices = self.choices().into_iter().map(|command| {
            let keys = DEFAULT_KEYS.iter().find(|(_, bound)| *bound == command);
            (command.name().to_owned(), keys.map_or("", |(keys, _)| keys).to_owned())
        });
        Screen {
            rows: self.view.rows(&self.document, &self.colors, &self.faults),
            faults: self.faults.iter().filter(|fault| fault.is_error).count(),
            name: self.name().to_owned(),
            is_modified: self.is_modified(),
            place: format!("{}:{}", place.line + 1, place.column + 1),
            bottom_cursor: self.prompt.is_some().then(|| length(&bottom)),
            bottom,
            choices: choices.collect(),
            terminal,
        }
    }

    pub fn scroll(&mut self, lines: isize) {
        self.view.scroll(lines, self.document.text());
    }

    /// Puts the cursor at a row and a cell of the screen.
    pub fn click(&mut self, row: usize, cell: usize, extend: bool) {
        let head = self.view.position(self.document.text(), row, cell);
        let anchor = if extend { self.document.selections().primary().anchor } else { head };
        self.marking = false;
        self.in_terminal = false;
        self.document.select(&Selections::new(vec![Selection { anchor, head }]));
    }

    pub const fn enter_terminal(&mut self) {
        self.in_terminal = self.terminal.is_some();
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

    pub fn open(&mut self, path: &str) -> Vec<Effect> {
        vec![self.send(Call::Open { path: path.to_owned() }, Waiting::Open)]
    }

    pub fn press(&mut self, key: Key) -> Vec<Effect> {
        self.message.clear();
        self.follows = true;
        if self.prompt.is_some() {
            let effects = self.press_in_prompt(key);
            self.ask_next();
            return effects;
        }
        if self.in_terminal && self.pending.is_empty() && !KEPT.contains(&key) {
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
            ([_], Some(character)) => {
                self.marking = false;
                let change = self.document.insert(character.encode_utf8(&mut [0; 4]));
                self.changed([change])
            }
            _ if chord.last() == Some(&CANCEL) => Vec::new(),
            _ => {
                self.message = format!("{} has no command", shown(&chord));
                Vec::new()
            }
        }
    }

    pub fn paste(&mut self, text: &str) -> Vec<Effect> {
        self.follows = true;
        let text = text.replace("\r\n", "\n");
        if let Some(prompt) = &mut self.prompt {
            prompt.input.extend(text.lines().next());
            return Vec::new();
        }
        if self.in_terminal {
            let grid = self.terminal.as_ref().map(|terminal| &terminal.grid);
            let has_marks = grid.is_some_and(|grid| grid.has_bracketed_paste);
            return self.type_in(pasted(&text, has_marks));
        }
        self.document.end_step();
        let change = self.document.insert(&text);
        self.document.end_step();
        self.marking = false;
        self.changed([change])
    }

    pub fn receive(&mut self, reply: Reply) -> Vec<Effect> {
        match (self.waiting.remove(&reply.id), reply.result) {
            (Some(Waiting::Open), Ok(Answer::Opened { file, path, text })) => {
                self.document = Document::new(Text::from(text.as_str()));
                self.colors = Colors::new(self.document.text().clone());
                self.faults.clear();
                self.changes.clear();
                self.host = Some(Host { file, path });
                self.view = View { top: 0, left: 0, ..self.view };
                self.revision = 0;
                self.saved = 0;
            }
            (Some(Waiting::Save { revision }), Ok(_)) => {
                self.saved = revision;
                let path = self.host.as_ref().map_or("", |host| &host.path);
                self.message = format!("Saved {path}");
            }
            (Some(Waiting::Save { .. }), Err(Problem::ChangedOnDisk)) => {
                let label = format!("{} changed on disk. Overwrite it? (y/n) ", self.name());
                self.ask(label, Purpose::Overwrite);
            }
            (Some(Waiting::Stage), Ok(_)) => self.message = format!("Staged {}", self.name()),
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
        let open = self.host.as_ref().map(|host| host.file);
        match event {
            Event::Colors { file, edits, first, removed, lines } if Some(file) == open => {
                self.colors.receive(edits, first, removed, lines);
            }
            Event::Faults { file, edits, faults } if Some(file) == open => {
                let newer = usize::try_from(self.revision - edits.min(self.revision));
                let newer = newer.unwrap_or(usize::MAX).min(self.changes.len());
                self.faults = faults;
                for change in self.changes.range(self.changes.len() - newer..) {
                    move_faults(&mut self.faults, change);
                }
                self.faults.sort_by_key(|fault| (fault.start, !fault.is_error));
            }
            Event::Asks { plugin, program } => {
                let label = format!("May the {plugin} plugin run {program} on the host? (y/n) ");
                let purpose = Purpose::Allow { plugin };
                self.questions.push_back(Prompt { label, input: String::new(), purpose });
                self.ask_next();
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
            _ => {}
        }
    }

    fn close_terminal(&mut self) {
        self.terminal = None;
        self.in_terminal = false;
        self.follows = true;
    }

    fn open_terminal(&mut self) -> Vec<Effect> {
        self.in_terminal = true;
        if self.terminal.is_some() {
            return Vec::new();
        }
        let (rows, cells) = self.terminal_size();
        self.terminal = Some(Terminal { rows, cells, ..Terminal::default() });
        let file = self.host.as_ref().map(|host| host.file);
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
        match self.host.as_ref().map(|host| host.file) {
            _ if self.is_modified() => self.message = format!("Save {} first", self.name()),
            None => self.message = "No file is open".into(),
            Some(file) => return vec![self.send(Call::Stage { file }, Waiting::Stage)],
        }
        Vec::new()
    }

    fn commit(&mut self, message: &str) -> Vec<Effect> {
        let Some(file) = self.host.as_ref().map(|host| host.file) else {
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

    /// What is wrong on the line of the cursor.
    fn fault_here(&self) -> Option<String> {
        let text = self.document.text();
        let line = |position| text.place(position).line;
        let here = line(self.document.selections().primary().head);
        let mut faults = self.faults.iter();
        let fault = faults.find(|fault| (line(fault.start)..=line(fault.end)).contains(&here));
        fault.map(|fault| fault.message.lines().collect::<Vec<_>>().join(" "))
    }

    fn next_fault(&mut self) {
        let head = self.document.selections().primary().head;
        let next = self.faults.iter().find(|fault| fault.start > head).or(self.faults.first());
        match next.map(|fault| fault.start) {
            Some(start) => self.document.select(&Selections::new(vec![Selection::cursor(start)])),
            None => self.message = "Nothing is wrong".into(),
        }
    }

    pub fn disconnect(&mut self, reason: &str) {
        reason.clone_into(&mut self.message);
    }

    pub fn run(&mut self, command: Command) -> Vec<Effect> {
        self.run_with(command, false)
    }

    fn run_with(&mut self, command: Command, extend: bool) -> Vec<Effect> {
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
        self.document.move_to(motion, extend || self.marking);
        Vec::new()
    }

    fn page(&self) -> usize {
        self.view.rows.saturating_sub(2).max(1)
    }

    fn run_other(&mut self, command: Command) -> Vec<Effect> {
        match command {
            Command::OpenFile if self.is_modified() => {
                self.message = format!("Save {} first", self.name());
            }
            Command::OpenFile => self.ask("Open file: ".into(), Purpose::OpenFile),
            Command::RunCommand => self.ask("Command: ".into(), Purpose::RunCommand),
            Command::Save => return self.save(false),
            Command::StageFile => return self.stage(),
            Command::Commit => self.ask("Commit message: ".into(), Purpose::Commit),
            Command::OpenTerminal => return self.open_terminal(),
            Command::OtherPane => self.in_terminal = !self.in_terminal && self.terminal.is_some(),
            Command::Quit if self.is_modified() => {
                let label = format!("{} is not saved. Quit anyway? (y/n) ", self.name());
                self.ask(label, Purpose::QuitAnyway);
            }
            Command::Quit => return vec![Effect::Quit],
            Command::Cancel => {
                self.marking = false;
                let head = self.document.selections().primary().head;
                self.document.select(&Selections::new(vec![Selection::cursor(head)]));
            }
            Command::SetMark => {
                self.marking = true;
                let cursors = self.document.selections().iter();
                let cursors = cursors.map(|selection| Selection::cursor(selection.head)).collect();
                self.document.select(&Selections::new(cursors));
            }
            Command::SelectAll => {
                let all = Selection { anchor: 0, head: self.document.text().len() };
                self.document.select(&Selections::new(vec![all]));
            }
            Command::NextFault => self.next_fault(),
            Command::CursorAbove => self.add_cursor(true),
            Command::CursorBelow => self.add_cursor(false),
            Command::Copy => {
                self.marking = false;
                return vec![Effect::Copy(self.document.copy())];
            }
            Command::Paste => return vec![Effect::Paste],
            _ => return self.edit(command),
        }
        Vec::new()
    }

    fn edit(&mut self, command: Command) -> Vec<Effect> {
        self.marking = false;
        let document = &mut self.document;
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
                return self.changed(changes);
            }
            Command::Redo => {
                let changes = document.redo();
                return self.changed(changes);
            }
            Command::DeleteLeft => document.delete_backward(),
            Command::DeleteRight => document.delete_forward(),
            Command::DeleteWordLeft => document.delete_word_backward(),
            Command::DeleteWordRight => document.delete_word_forward(),
            Command::Indent => document.insert("    "),
            _ => document.insert("\n"),
        };
        self.changed([change])
    }

    fn add_cursor(&mut self, above: bool) {
        let mut moved = self.document.clone();
        moved.move_to(if above { Motion::Up } else { Motion::Down }, false);
        let all = self.document.selections().iter().chain(moved.selections().iter()).collect();
        self.document.select(&Selections::new(all));
    }

    fn changed(&mut self, changes: impl IntoIterator<Item = Change>) -> Vec<Effect> {
        let mut effects = Vec::new();
        for change in changes {
            if change.is_empty() {
                continue;
            }
            self.revision += 1;
            self.colors.change(&change);
            move_faults(&mut self.faults, &change);
            self.changes.push_back(change.clone());
            if self.changes.len() > OLD_CHANGES {
                self.changes.pop_front();
            }
            if let Some(file) = self.host.as_ref().map(|host| host.file) {
                effects.push(self.send(Call::Edit { file, change }, Waiting::Nothing));
            }
        }
        effects
    }

    fn save(&mut self, overwrite: bool) -> Vec<Effect> {
        let Some(file) = self.host.as_ref().map(|host| host.file) else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        self.document.end_step();
        let waiting = Waiting::Save { revision: self.revision };
        vec![self.send(Call::Save { file, overwrite }, waiting)]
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
                (Some('y'), Purpose::Overwrite) => self.save(true),
                (Some('y'), Purpose::Allow { plugin }) => {
                    vec![self.send(Call::Allow { plugin }, Waiting::Nothing)]
                }
                (Some('y'), _) => vec![Effect::Quit],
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
            (Purpose::OpenFile, _) if !prompt.input.is_empty() => self.open(&prompt.input),
            (Purpose::Commit, _) if !prompt.input.is_empty() => self.commit(&prompt.input),
            (Purpose::RunCommand, Some(command)) => self.run(command),
            (Purpose::RunCommand, None) => {
                self.message = format!("No command matches {}", prompt.input);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

/// How many changes stay for faults that arrive late.
const OLD_CHANGES: usize = 1000;

fn move_faults(faults: &mut [Fault], change: &Change) {
    for fault in faults {
        fault.start = change.map(fault.start, Side::After);
        fault.end = change.map(fault.end, Side::Before).max(fault.start);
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
