use std::env;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event as Told, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use text_editor_protocol::{Answer, Event, Grid, Hue, Run, TerminalId};

use crate::console::{self, Console, Order, Sight, Step};
use crate::environment::Environment;
use crate::later::Later;

/// The pause between two pictures, so that a flood of output stays below 250 of them a second.
const PAUSE: Duration = Duration::from_millis(4);

type Failure = Box<dyn std::error::Error + Send + Sync>;

enum Job {
    Output(Vec<u8>),
    Resize(Size),
    Program(Later),
    Run(Order),
    End,
}

#[derive(Clone, Copy, Debug)]
pub struct Size {
    pub rows: u16,
    pub cells: u16,
}

impl Size {
    fn for_program(self) -> PtySize {
        PtySize { rows: self.rows.max(1), cols: self.cells.max(2), pixel_width: 0, pixel_height: 0 }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        self.rows.max(1).into()
    }

    fn columns(&self) -> usize {
        self.cells.max(2).into()
    }
}

/// Sends what the emulator answers to the program, such as the place of the cursor.
#[derive(Clone)]
struct Answers(Sender<Vec<u8>>);

impl EventListener for Answers {
    fn send_event(&self, event: Told) {
        if let Told::PtyWrite(text) = event {
            let _ = self.0.send(text.into_bytes());
        }
    }
}

/// A shell in a terminal. It ends when this value goes away.
pub struct Terminal {
    jobs: SyncSender<Job>,
    input: Sender<Vec<u8>>,
    shell: Box<dyn ChildKiller + Send + Sync>,
}

impl Terminal {
    pub fn start(
        id: TerminalId,
        folder: &Path,
        environment: Option<&Environment>,
        size: Size,
        tell: impl Fn(Event) + Send + 'static,
    ) -> Result<Self, Failure> {
        let pair = native_pty_system().openpty(size.for_program())?;
        let mut command = CommandBuilder::new_default_prog();
        command.cwd(folder);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        if let Some(environment) = environment {
            for (name, value) in environment.variables() {
                match value {
                    Some(value) => command.env(name, value),
                    None => command.env_remove(name),
                }
            }
            let path = command.get_env("PATH").unwrap_or_default().to_owned();
            let folders = environment.programs().into_iter().chain(env::split_paths(&path));
            command.env("PATH", env::join_paths(folders)?);
        }
        let mut child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let shell = child.clone_killer();
        let number = child.process_id();
        let mut output = pair.master.try_clone_reader()?;
        let mut keyboard = pair.master.take_writer()?;

        // A full queue makes the reader wait, and then the program too.
        let (jobs, waiting) = sync_channel(16);
        let (input, typed) = channel::<Vec<u8>>();
        thread::spawn(move || {
            for bytes in typed {
                if keyboard.write_all(&bytes).and_then(|()| keyboard.flush()).is_err() {
                    break;
                }
            }
        });
        let heard = jobs.clone();
        thread::spawn(move || {
            let mut buffer = vec![0; 16 * 1024];
            while let Ok(length @ 1..) = output.read(&mut buffer) {
                if heard.send(Job::Output(buffer[..length].to_vec())).is_err() {
                    break;
                }
            }
        });
        let ended = jobs.clone();
        thread::spawn(move || {
            let _ = child.wait();
            let _ = ended.send(Job::End);
        });
        let answers = Answers(input.clone());
        thread::spawn(move || {
            let shell = Shell { number, terminal: pair.master.as_ref() };
            show(id, size, answers, &shell, &waiting, &tell);
        });
        Ok(Self { jobs, input, shell })
    }

    pub fn type_in(&self, bytes: Vec<u8>) {
        let _ = self.input.send(bytes);
    }

    /// Answers with the program that runs besides the shell.
    pub fn name_program(&self, later: Later) {
        let _ = self.jobs.send(Job::Program(later));
    }

    /// Runs code with the Python in the terminal, and starts one first if the shell waits.
    pub fn run(&self, order: Order) {
        let _ = self.jobs.send(Job::Run(order));
    }

    pub fn resize(&self, size: Size) {
        let _ = self.jobs.send(Job::Resize(size));
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.shell.kill();
        let _ = self.jobs.send(Job::End);
    }
}

struct Shell<'a> {
    /// The number of its process.
    number: Option<u32>,
    terminal: &'a dyn MasterPty,
}

impl Shell<'_> {
    /// The program that has the keyboard, unless it is the shell.
    #[cfg(unix)]
    fn program(&self) -> Option<String> {
        let leader = u32::try_from(self.terminal.process_group_leader()?).ok()?;
        if Some(leader) == self.number {
            return None;
        }
        let name = std::fs::read_to_string(format!("/proc/{leader}/comm"));
        Some(name.map_or_else(|_| "A program".into(), |name| name.trim().to_owned()))
    }

    /// The newest program that the shell has started and that still runs.
    #[cfg(windows)]
    fn program(&self) -> Option<String> {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
        let mut system = System::new();
        let kind = ProcessRefreshKind::nothing();
        system.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
        let shell = Pid::from_u32(self.number?);
        let children = system.processes().values().filter(|other| other.parent() == Some(shell));
        let newest = children.max_by_key(|child| child.start_time())?;
        let name = Path::new(newest.name()).file_stem()?;
        Some(name.to_string_lossy().into_owned())
    }
}

fn show(
    id: TerminalId,
    size: Size,
    answers: Answers,
    shell: &Shell<'_>,
    jobs: &Receiver<Job>,
    tell: &impl Fn(Event),
) {
    let keyboard = answers.0.clone();
    let mut term = Term::new(Config::default(), &size, answers);
    let mut parser: Processor = Processor::new();
    let mut console = Console::new(Instant::now());
    let mut has_ended = false;
    loop {
        // Code can wait for a time when the program in the terminal says nothing.
        let limit = if console.is_waiting() { console::PAUSE } else { Duration::MAX };
        let first = match jobs.recv_timeout(limit) {
            Ok(job) => Some(job),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let is_new = first.is_some();
        for job in first.into_iter().chain(jobs.try_iter()) {
            match job {
                Job::Output(bytes) => parser.advance(&mut term, &bytes),
                Job::Resize(size) => {
                    term.resize(size);
                    let _ = shell.terminal.resize(size.for_program());
                }
                Job::Program(later) => later.answer(Ok(Answer::Program(shell.program()))),
                Job::Run(order) => console.add(order, Instant::now()),
                Job::End => has_ended = true,
            }
        }
        match console.step(&sight(&term), || shell.program(), Instant::now()) {
            Some(Step::Type(text)) => drop(keyboard.send(text.into_bytes())),
            Some(Step::Tell(text)) => tell(Event::Notice(text)),
            None => {}
        }
        if !is_new {
            continue;
        }
        tell(Event::Terminal { terminal: id, grid: grid(&term) });
        if has_ended {
            break;
        }
        thread::sleep(PAUSE);
    }
    tell(Event::Ended { terminal: id });
}

fn sight(term: &Term<Answers>) -> Sight {
    let cursor = term.grid().cursor.point;
    let row = &term.grid()[cursor.line];
    let cells = |columns: std::ops::Range<usize>| {
        columns.map(|column| row[Column(column)].c).collect::<String>()
    };
    Sight {
        before: cells(0..cursor.column.0),
        after: cells(cursor.column.0..term.columns()),
        row: term.history_size() + usize::from(number(cursor.line.0)),
    }
}

fn grid(term: &Term<Answers>) -> Grid {
    let mode = term.mode();
    let cursor = term.grid().cursor.point;
    let place = (number(cursor.line.0), number(cursor.column.0));
    let rows = (0..term.screen_lines()).map(|row| line(term, row));
    Grid {
        rows: rows.collect(),
        cursor: mode.contains(TermMode::SHOW_CURSOR).then_some(place),
        has_application_arrows: mode.contains(TermMode::APP_CURSOR),
        has_bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
    }
}

fn line(term: &Term<Answers>, row: usize) -> Vec<Run> {
    let row = &term.grid()[Line(i32::from(number(row)))];
    let mut runs: Vec<Run> = Vec::new();
    let mut end = 0;
    for column in 0..term.columns() {
        let cell = &row[Column(column)];
        if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let (mut fore, mut back) = (hue(cell.fg), hue(cell.bg));
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fore, &mut back);
        }
        let at = number(column);
        let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
        if cell.c == ' ' && back == Hue::Page {
            continue;
        }
        let is_bold = cell.flags.contains(Flags::BOLD);
        let is_next =
            |run: &Run| end == at && run.fore == fore && run.back == back && run.is_bold == is_bold;
        if !runs.last().is_some_and(is_next) {
            runs.push(Run { cell: at, text: String::new(), width: 0, fore, back, is_bold });
        }
        if let Some(run) = runs.last_mut() {
            run.text.push(cell.c);
            run.text.extend(cell.zerowidth().into_iter().flatten());
            run.width += width;
        }
        end = at + width;
    }
    runs
}

fn hue(color: Color) -> Hue {
    match color {
        Color::Spec(rgb) => Hue::Rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(index) => Hue::Index(index),
        Color::Named(NamedColor::Background) => Hue::Page,
        Color::Named(name) => u8::try_from(name as usize).map_or(Hue::Text, Hue::Index),
    }
}

fn number<T: TryInto<u16>>(value: T) -> u16 {
    value.try_into().unwrap_or_default()
}
