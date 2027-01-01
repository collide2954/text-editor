use std::cell;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event as Told, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use text_editor_protocol::{
    Answer, Event, Grid, Hue, LONGEST_FRAME, Problem, Run, Scrollback, TerminalId,
};

use crate::console::{self, Console, Piece, Sight, Step};
use crate::environment::Environment;
use crate::later::Later;
use crate::shell::line as command_line;

/// Pause between two frames, which limits continuous output to less than 250 frames per second.
const PAUSE: Duration = Duration::from_millis(4);
/// Maximum time without a new frame while more output arrives, because the output can be endless.
const LONGEST_WAIT: Duration = Duration::from_millis(16);

/// Interval between two checks whether a new shell reads keys, before the first command or code runs.
const LOOK: Duration = Duration::from_millis(10);
/// Maximum time that the first command waits for the new shell to read keys. A shell that loads many
/// tools can take several seconds.
const LONGEST_START: Duration = Duration::from_secs(15);
/// Time without output after which a new shell counts as ready even if it does not read keys. A
/// simple shell such as `dash` prints its prompt and then reads whole lines.
const SILENCE: Duration = Duration::from_millis(500);

/// The keys that clear the input line of a shell for any cursor position: `Ctrl+E` and `Ctrl+U`. On
/// Windows they are `Ctrl+Home` and `Ctrl+End` instead of `Escape`, because `Escape` and the
/// character after it would be read as one key.
const EMPTY: &str = if cfg!(windows) { "\u{1b}[1;5H\u{1b}[1;5F" } else { "\u{5}\u{15}" };

/// Number of lines that the emulator keeps above the screen.
const SCROLLBACK: usize = 10_000;
/// Maximum size of the text of a terminal in bytes. The answer with it must fit into one frame.
const LONGEST_TEXT: usize = LONGEST_FRAME as usize - 1024;

/// The empty cells beside a character that is two cells wide.
const SPACERS: Flags = Flags::WIDE_CHAR_SPACER.union(Flags::LEADING_WIDE_CHAR_SPACER);

type Failure = Box<dyn std::error::Error + Send + Sync>;

enum Job {
    Output(Vec<u8>),
    Resize(Size),
    Program(Later),
    Text(Later),
    Run(Command, Later),
    /// Whether the code is the first input of the terminal, as in [`Command`].
    Code(Piece, bool),
    End,
}

/// A command to run in the shell of a terminal.
struct Command {
    folder: PathBuf,
    words: Vec<String>,
    /// Whether this is the first input of the terminal. A program that runs at this point belongs
    /// to the startup of the shell.
    is_first: bool,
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

/// Sends the responses of the emulator to the program, such as the cursor position.
#[derive(Clone)]
struct Answers(Sender<Vec<u8>>);

impl EventListener for Answers {
    fn send_event(&self, event: Told) {
        if let Told::PtyWrite(text) = event {
            let _ = self.0.send(text.into_bytes());
        }
    }
}

/// A shell in a terminal. Dropping this value kills the shell.
pub struct Terminal {
    jobs: SyncSender<Job>,
    input: Sender<Vec<u8>>,
    shell: Box<dyn ChildKiller + Send + Sync>,
    /// The process ID of the shell.
    number: Option<u32>,
    is_new: cell::Cell<bool>,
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
            let path = command.get_env("PATH").unwrap_or_default().to_owned();
            for (name, value) in environment.activation(&path) {
                match value {
                    Some(value) => command.env(name, value),
                    None => command.env_remove(name),
                }
            }
        }
        let mut child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let shell = child.clone_killer();
        let number = child.process_id();
        let mut output = pair.master.try_clone_reader()?;
        let mut keyboard = pair.master.take_writer()?;

        // A full queue blocks the reader thread, and then also the program that writes the output.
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
        Ok(Self { jobs, input, shell, number, is_new: cell::Cell::new(true) })
    }

    pub fn type_in(&self, bytes: Vec<u8>) {
        self.is_new.set(false);
        let _ = self.input.send(bytes);
    }

    /// Runs a command in a folder, unless another program is running or an earlier command waits for
    /// the shell to start.
    pub fn run(&self, folder: PathBuf, words: Vec<String>, later: Later) {
        let is_first = self.is_new.replace(false);
        let _ = self.jobs.send(Job::Run(Command { folder, words, is_first }, later));
    }

    /// Runs code with the interpreter in the terminal. If only the shell runs, it starts the
    /// interpreter first.
    pub fn run_code(&self, piece: Piece) {
        let is_first = self.is_new.replace(false);
        let _ = self.jobs.send(Job::Code(piece, is_first));
    }

    /// Returns the full path of a file in the output of a program. Most programs print paths
    /// relative to the working directory of the shell, and some relative to a folder above it.
    pub fn locate(&self, name: &str) -> Option<PathBuf> {
        let folder = folder(self.number?)?;
        let found = folder.ancestors().map(|folder| folder.join(name)).find(|path| path.is_file());
        dunce::canonicalize(found?).ok()
    }

    /// Answers with the name of the program that is running in the shell, if there is one.
    pub fn name_program(&self, later: Later) {
        let _ = self.jobs.send(Job::Program(later));
    }

    /// Answers with the text of the scrollback and the screen.
    pub fn send_text(&self, later: Later) {
        let _ = self.jobs.send(Job::Text(later));
    }

    pub fn resize(&self, size: Size) {
        let _ = self.jobs.send(Job::Resize(size));
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // If the channel is closed, the shell has exited, and its process ID can belong to another
        // process.
        if self.jobs.send(Job::End).is_ok() {
            let _ = self.shell.kill();
        }
    }
}

struct Shell<'a> {
    /// The process ID of the shell.
    number: Option<u32>,
    terminal: &'a dyn MasterPty,
}

impl Shell<'_> {
    /// Returns the input that runs a command in the shell.
    fn line(&self, command: &Command) -> Result<String, Problem> {
        if let Some(program) = self.program().filter(|_| !command.is_first) {
            return Err(Problem::System(format!("{program} is running in the terminal")));
        }
        let folder = Some(command.folder.as_path());
        let folder = folder.filter(|folder| !self.number.is_some_and(|shell| is_in(shell, folder)));
        let line = command_line(folder, &command.words).map_err(|word| {
            Problem::System(format!("Could not run the command: {word:?} cannot be quoted"))
        })?;
        Ok(format!("{EMPTY}{line}\r"))
    }

    /// Returns the name of the foreground program, unless it is the shell.
    #[cfg(unix)]
    fn program(&self) -> Option<String> {
        let leader = u32::try_from(self.terminal.process_group_leader()?).ok()?;
        if Some(leader) == self.number {
            return None;
        }
        let name = std::fs::read_to_string(format!("/proc/{leader}/comm"));
        Some(name.map_or_else(|_| "A program".into(), |name| name.trim().to_owned()))
    }

    /// Returns the name of the newest child process of the shell that is still running.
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

/// Whether a folder is the working directory of a process. Returns `false` if the system does not
/// provide the working directory.
#[cfg(unix)]
fn is_in(process: u32, folder: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let place = |path: &Path| {
        let data = std::fs::metadata(path).ok()?;
        Some((data.dev(), data.ino()))
    };
    let own = place(format!("/proc/{process}/cwd").as_ref());
    own.is_some() && own == place(folder)
}

#[cfg(windows)]
const fn is_in(_: u32, _: &Path) -> bool {
    false
}

/// Whether the shell has turned off canonical mode, to read each key. Before that, the terminal
/// echoes a typed line, and the shell then shows it again.
#[cfg(unix)]
fn reads_keys(terminal: &dyn MasterPty) -> bool {
    let lines = rustix::termios::LocalModes::ICANON.bits();
    terminal.get_termios().is_none_or(|state| state.local_flags.bits() & lines == 0)
}

#[cfg(windows)]
const fn reads_keys(_: &dyn MasterPty) -> bool {
    true
}

/// Returns the working directory of a process.
#[cfg(unix)]
fn folder(process: u32) -> Option<PathBuf> {
    dunce::canonicalize(format!("/proc/{process}/cwd")).ok()
}

#[cfg(windows)]
fn folder(process: u32) -> Option<PathBuf> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let process = Pid::from_u32(process);
    let mut system = System::new();
    let kind = ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always);
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[process]), true, kind);
    dunce::canonicalize(system.process(process)?.cwd()?).ok()
}

fn show(
    id: TerminalId,
    size: Size,
    answers: Answers,
    shell: &Shell<'_>,
    jobs: &Receiver<Job>,
    tell: &impl Fn(Event),
) {
    let input = answers.0.clone();
    let mut term = new_term(size, answers);
    let mut parser: Processor = Processor::new();
    let mut has_ended = false;
    let mut early: Option<(Command, Later)> = None;
    let mut last_output: Option<Instant> = None;
    let mut console = Console::default();
    let mut has_early_code = false;
    let run = |command: &Command, later: Later| {
        later.answer(shell.line(command).map(|line| {
            let _ = input.send(line.into_bytes());
            Answer::Done
        }));
    };
    loop {
        let is_silent = last_output.is_some_and(|last| last.elapsed() > SILENCE);
        let is_ready = |asked: Instant| {
            is_silent || reads_keys(shell.terminal) || asked.elapsed() > LONGEST_START
        };
        if let Some((command, later)) = early.take_if(|(_, later)| is_ready(later.asked)) {
            run(&command, later);
        }
        if let Some(asked) = console.asked()
            && (!has_early_code || is_ready(asked))
        {
            let is_first = std::mem::take(&mut has_early_code);
            let program = || shell.program().filter(|_| !is_first);
            match console.step(&sight(&term), program, Instant::now()) {
                Some(Step::Start(interpreter)) => match command_line(None, &[interpreter]) {
                    Ok(line) => drop(input.send(format!("{EMPTY}{line}\r").into_bytes())),
                    Err(word) => {
                        console = Console::default();
                        let problem = format!("Could not run the code: {word:?} cannot be quoted");
                        tell(Event::Notice(problem));
                    }
                },
                Some(Step::Type(text)) => drop(input.send(text.into_bytes())),
                Some(Step::Notice(text)) => tell(Event::Notice(text)),
                None => {}
            }
        }
        let interval = if early.is_some() || has_early_code { LOOK } else { console::PAUSE };
        let waits = early.is_some() || console.is_waiting();
        let look = waits.then(|| Instant::now() + interval);
        let Ok(first) = next(jobs, held_until(&parser).into_iter().chain(look).min()) else {
            break;
        };
        let is_late = || held_until(&parser).is_some_and(|until| until <= Instant::now());
        if first.is_none() && !is_late() {
            continue;
        }
        let until = Instant::now() + LONGEST_WAIT;
        for job in first.into_iter().chain(jobs.try_iter()) {
            match job {
                Job::Output(bytes) => {
                    parser.advance(&mut term, &bytes);
                    last_output = Some(Instant::now());
                }
                Job::Resize(size) => {
                    term.resize(size);
                    let _ = shell.terminal.resize(size.for_program());
                }
                Job::Program(later) => later.answer(Ok(Answer::Program(shell.program()))),
                Job::Text(later) => {
                    later.answer(Ok(Answer::Text(end_of(&text(&term), LONGEST_TEXT).to_owned())));
                }
                Job::Run(_, later) if early.is_some() => {
                    let problem = "The terminal is still starting";
                    later.answer(Err(Problem::System(problem.into())));
                }
                Job::Run(command, later) if command.is_first => early = Some((command, later)),
                Job::Run(command, later) => run(&command, later),
                Job::Code(piece, is_first) => {
                    has_early_code |= is_first;
                    console.add(piece, Instant::now());
                }
                Job::End => has_ended = true,
            }
            if Instant::now() >= until {
                break;
            }
        }
        if has_ended || held_until(&parser).is_some_and(|until| until <= Instant::now()) {
            parser.stop_sync(&mut term);
        }
        tell(Event::Terminal { terminal: id, grid: grid(&term) });
        if has_ended {
            break;
        }
        thread::sleep(PAUSE);
    }
    tell(Event::Ended { terminal: id });
}

fn new_term(size: Size, answers: Answers) -> Term<Answers> {
    let config = Config { scrolling_history: SCROLLBACK, ..Config::default() };
    Term::new(config, &size, answers)
}

/// Returns the time at which synchronized output expires, if the program has started it. The parser
/// buffers the output until then.
fn held_until(parser: &Processor) -> Option<Instant> {
    parser.sync_timeout().sync_timeout()
}

/// Waits for the next job. Returns `None` if `until` passes first.
fn next(jobs: &Receiver<Job>, until: Option<Instant>) -> Result<Option<Job>, RecvTimeoutError> {
    let Some(until) = until else {
        return jobs.recv().map(Some).map_err(|_| RecvTimeoutError::Disconnected);
    };
    match jobs.recv_timeout(until.saturating_duration_since(Instant::now())) {
        Err(RecvTimeoutError::Timeout) => Ok(None),
        job => job.map(Some),
    }
}

/// Returns the line of the cursor.
fn sight(term: &Term<Answers>) -> Sight {
    let cursor = term.grid().cursor.point;
    let row = &term.grid()[cursor.line];
    let cells = |columns: std::ops::Range<usize>| -> String {
        columns.map(|column| shown(&row[Column(column)])).collect()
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
        scrollback: match term.grid().history_size() {
            _ if mode.contains(TermMode::ALT_SCREEN) => Scrollback::AlternateScreen,
            0 => Scrollback::Empty,
            _ => Scrollback::HasLines,
        },
    }
}

fn line(term: &Term<Answers>, row: usize) -> Vec<Run> {
    let row = &term.grid()[Line(i32::from(number(row)))];
    let mut runs: Vec<Run> = Vec::new();
    let mut end = 0;
    for column in 0..term.columns() {
        let cell = &row[Column(column)];
        if cell.flags.intersects(SPACERS) {
            continue;
        }
        let (mut fore, mut back) = (hue(cell.fg), hue(cell.bg));
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fore, &mut back);
        }
        let at = number(column);
        let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
        let shown = shown(cell);
        if shown == ' ' && back == Hue::Page {
            continue;
        }
        let is_bold = cell.flags.contains(Flags::BOLD);
        let is_next = |run: &Run| {
            let is_same = run.fore == fore && run.back == back && run.is_bold == is_bold;
            end == at && is_same && !has_joined(&run.text, shown)
        };
        if !runs.last().is_some_and(is_next) {
            runs.push(Run { cell: at, text: String::new(), width: 0, fore, back, is_bold });
        }
        if let Some(run) = runs.last_mut() {
            run.text.push(shown);
            // In the emulator, a sign such as the heart has one cell, also if it is an emoji.
            let marks = cell.zerowidth().into_iter().flatten();
            run.text.extend(marks.filter(|mark| width == 2 || **mark != '\u{fe0f}'));
            run.width += width;
        }
        end = at + width;
    }
    runs
}

/// Whether the last characters of a run belong to the emoji before them, and `next` does not. In the
/// emulator, each of them has its own cells, but the window draws them in the cells of one emoji.
fn has_joined(run: &str, next: char) -> bool {
    const JOINER: char = '\u{200d}';
    let is_color = |character| matches!(character, '\u{1f3fb}'..='\u{1f3ff}');
    let mut before = run.chars().rev().filter(|character| *character != '\u{fe0f}');
    let is_joined = match (before.next(), before.next()) {
        (Some(JOINER), _) => return false,
        (Some(last), other) => is_color(last) || other == Some(JOINER),
        (None, _) => false,
    };
    is_joined && !is_color(next)
}

/// Returns the text of the scrollback and the screen. The rows of a wrapped line are joined, and
/// trailing spaces and the blank lines at the end are removed.
fn text(term: &Term<Answers>) -> String {
    let grid = term.grid();
    let mut text = String::new();
    for row in (grid.topmost_line().0..=grid.bottommost_line().0).map(|line| &grid[Line(line)]) {
        let cells = (0..term.columns()).map(|column| &row[Column(column)]);
        for cell in cells.filter(|cell| !cell.flags.intersects(SPACERS)) {
            text.push(shown(cell));
            text.extend(cell.zerowidth().into_iter().flatten());
        }
        if !row[term.last_column()].flags.contains(Flags::WRAPLINE) {
            text.truncate(text.trim_end_matches(' ').len());
            text.push('\n');
        }
    }
    text.truncate(text.trim_end_matches([' ', '\n']).len());
    text
}

/// Returns the last lines of a string that fit into `limit` bytes.
fn end_of(text: &str, limit: usize) -> &str {
    let end = &text[text.ceil_char_boundary(text.len().saturating_sub(limit))..];
    let is_whole = end.len() == text.len();
    let line = end.find('\n').filter(|_| !is_whole).map_or(0, |line_end| line_end + 1);
    &end[line..]
}

/// Returns the visible character of a cell. The emulator stores a tab in one cell, with empty cells
/// after it.
const fn shown(cell: &Cell) -> char {
    if cell.c == '\t' { ' ' } else { cell.c }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug)]
    struct Killer(Sender<()>);

    impl ChildKiller for Killer {
        fn kill(&mut self) -> std::io::Result<()> {
            self.0.send(()).map_err(std::io::Error::other)
        }

        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            Box::new(self.clone())
        }
    }

    const fn size(rows: u16, cells: u16) -> Size {
        Size { rows, cells }
    }

    fn after(size: Size, output: &str) -> Term<Answers> {
        let mut term = new_term(size, Answers(channel().0));
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, output.as_bytes());
        term
    }

    #[test]
    fn the_text_has_each_line_of_the_output_once_and_whole() {
        let small = size(3, 10);
        for (output, expected) in [
            ("", ""),
            ("one  \r\n\r\ntwo \r\n\r\n\r\n", "one\n\ntwo"),
            ("1\r\n2\r\n3\r\n4\r\n5", "1\n2\n3\n4\n5"),
            ("0123456789abcdefghijklm\r\nn", "0123456789abcdefghijklm\nn"),
            ("0123456789\r\nabc", "0123456789\nabc"),
            ("0123456  9 bc", "0123456  9 bc"),
            ("012345678\u{65e5}\u{672c}", "012345678\u{65e5}\u{672c}"),
            ("e\u{301}\u{1f980}!", "e\u{301}\u{1f980}!"),
            ("a\tb", "a       b"),
            ("\u{1b}[1;31mred\u{1b}[0m", "red"),
        ] {
            assert_eq!(text(&after(small, output)), expected, "{output:?}");
        }
    }

    #[test]
    fn a_letter_after_an_emoji_of_several_characters_stays_in_its_cell() {
        let runs = |output: &str| -> Vec<(u16, String)> {
            let runs = line(&after(size(1, 20), output), 0);
            runs.into_iter().map(|run| (run.cell, run.text)).collect()
        };
        let hand = "\u{1f44d}\u{1f3fd}";
        assert_eq!(runs(&format!("a{hand}bc")), [(0, format!("a{hand}")), (5, "bc".into())]);
        let pilot = "\u{1f469}\u{1f3fd}\u{200d}\u{1f680}";
        assert_eq!(runs(&format!("{pilot}b")), [(0, pilot.into()), (6, "b".into())]);
        // The heart has one cell, and the smile has two.
        assert_eq!(runs("\u{2764}\u{fe0f}b"), [(0, "\u{2764}b".into())]);
        assert_eq!(runs("\u{1f600}\u{fe0f}b"), [(0, "\u{1f600}\u{fe0f}b".into())]);
        assert_eq!(runs("\u{65e5}e\u{301}b"), [(0, "\u{65e5}e\u{301}b".into())]);
    }

    #[test]
    fn the_scrollback_has_a_limit() {
        let lines: Vec<_> = (0..SCROLLBACK + 50).map(|line| line.to_string()).collect();
        let text = text(&after(size(4, 20), &lines.join("\r\n")));
        assert_eq!(text.lines().count(), SCROLLBACK + 4);
        assert_eq!(text.lines().next(), Some("46"));
    }

    #[test]
    fn the_scrollback_and_the_alternate_screen_are_reported() {
        let small = size(3, 10);
        let shown = |output: &str| grid(&after(small, output)).scrollback;
        assert_eq!(shown("text"), Scrollback::Empty);
        let lines = "1\r\n2\r\n3\r\n4";
        assert_eq!(shown(lines), Scrollback::HasLines);
        let vim = format!("{lines}\u{1b}[?1049h\u{1b}[Hvim");
        assert_eq!(shown(&vim), Scrollback::AlternateScreen);
        assert_eq!(text(&after(small, &vim)), "vim");
        assert_eq!(shown(&format!("{vim}\u{1b}[?1049l")), Scrollback::HasLines);
    }

    #[test]
    fn a_text_that_is_too_long_keeps_its_end() {
        let text = "one\ntwo\u{e9}\nthree";
        assert_eq!(end_of(text, text.len()), text);
        assert_eq!(end_of(text, text.len() - 1), "two\u{e9}\nthree");
        assert_eq!(end_of(text, 7), "three");
        assert_eq!(end_of("\u{e9}\u{e9}", 3), "\u{e9}");
    }

    /// The system can have given the number of its process to another one.
    #[test]
    fn a_shell_that_has_ended_is_not_ended_again() {
        let (killed, kills) = channel();
        let (jobs, waiting) = sync_channel(16);
        let shell = Box::new(Killer(killed));
        let terminal = |jobs, shell| Terminal {
            jobs,
            input: channel().0,
            shell,
            number: None,
            is_new: cell::Cell::new(true),
        };
        let first = terminal(jobs, shell.clone());
        drop(first);
        assert_eq!(kills.try_iter().count(), 1);
        drop(waiting);
        let last = terminal(sync_channel(16).0, shell);
        drop(last);
        assert_eq!(kills.try_iter().count(), 0);
    }
}
