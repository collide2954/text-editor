use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::thread;
use std::time::Duration;

use alacritty_terminal::event::{Event as Told, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use text_editor_protocol::{Event, Grid, Hue, Run, TerminalId};

/// The pause between two pictures, so that a flood of output stays below 250 of them a second.
const PAUSE: Duration = Duration::from_millis(4);

type Failure = Box<dyn std::error::Error + Send + Sync>;

enum Job {
    Output(Vec<u8>),
    Resize(Size),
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
        size: Size,
        tell: impl Fn(Event) + Send + 'static,
    ) -> Result<Self, Failure> {
        let pair = native_pty_system().openpty(size.for_program())?;
        let mut command = CommandBuilder::new_default_prog();
        command.cwd(folder);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        let mut child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let shell = child.clone_killer();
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
        thread::spawn(move || show(id, size, answers, pair.master.as_ref(), &waiting, &tell));
        Ok(Self { jobs, input, shell })
    }

    pub fn type_in(&self, bytes: Vec<u8>) {
        let _ = self.input.send(bytes);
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

fn show(
    id: TerminalId,
    size: Size,
    answers: Answers,
    program: &dyn MasterPty,
    jobs: &Receiver<Job>,
    tell: &impl Fn(Event),
) {
    let mut term = Term::new(Config::default(), &size, answers);
    let mut parser: Processor = Processor::new();
    let mut has_ended = false;
    while let Ok(first) = jobs.recv() {
        for job in std::iter::once(first).chain(jobs.try_iter()) {
            match job {
                Job::Output(bytes) => parser.advance(&mut term, &bytes),
                Job::Resize(size) => {
                    term.resize(size);
                    let _ = program.resize(size.for_program());
                }
                Job::End => has_ended = true,
            }
        }
        tell(Event::Terminal { terminal: id, grid: grid(&term) });
        if has_ended {
            break;
        }
        thread::sleep(PAUSE);
    }
    tell(Event::Ended { terminal: id });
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
