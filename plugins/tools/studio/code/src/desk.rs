use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::mem;
use std::time::Duration;

use serde_json::Value;
use text_editor_interface::{FromPlugin, LARGEST_PAGE, PageFormat, PictureId, path};
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::Instant;

use crate::cells::{Book, Cell, CellId, Format, Status, runnable};
use crate::contents::{Contents, MEGABYTE, Page, Part};
use crate::job::{Ended, Job};
use crate::kernel::{End, INTERRUPTED, Kernel, PACKAGE, Stop, Table, Told};
use crate::layout::WIDEST;
use crate::render::Rendered;

mod probe;
mod trials;

pub use probe::Variable;
pub use trials::{Compared, Comparison};

use trials::{Trials, parameter_at};

/// The note of a cell without a result that was in the queue when a cell before it failed, or when
/// the user interrupted the kernel.
const SKIPPED: &str = "This cell did not run";
pub const NOT_FOLDED: &str = "No result to fold here";
/// The note of a run that was in progress when the kernel ended.
const LOST: &str = "The kernel ended here";
/// The note of a result that was removed.
const REMOVED: &str =
    "This result was removed, because the results of all open files were too large";
/// Number of rows of a table that the kernel sends at once.
const ROWS: usize = 1000;
/// Number of bytes after which the kernel sends no more rows at once.
const LOAD: usize = 2 * 1024 * 1024;
/// Number of bytes after which a table loads no more rows. The lines of the view need about four times
/// as many.
const FULL: usize = 8 * 1024 * 1024;
/// Maximum number of inputs of the console that are kept.
const ENTRIES: usize = 100;
/// Time after which the kernel stops a question that no command of the user has caused, because the next
/// cell waits for it.
const SLOW: Duration = Duration::from_secs(3);

/// Runs code in order, and reports its state to [`Desk::hear`]. It ends when this is dropped.
pub trait Runner {
    fn run(&self, number: u64, code: &str);
    /// Evaluates an expression without a run.
    fn ask(&self, number: u64, expression: &str);
    fn interrupt(&self);
}

impl Runner for Kernel {
    fn run(&self, number: u64, code: &str) {
        self.run(number, code);
    }

    fn ask(&self, number: u64, expression: &str) {
        self.ask(number, expression);
    }

    fn interrupt(&self) {
        self.interrupt();
    }
}

/// Starts a kernel in a folder. The number identifies the kernel in its events.
pub type Start = Box<dyn Fn(u64, &str) -> Box<dyn Runner>>;

/// The purpose of a run, by which its outputs are found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Purpose {
    Cell(CellId),
    /// The input of the console with this number.
    Console(u64),
    /// A cell in the comparison with this number, for one of its values.
    Trial {
        number: u64,
        value: usize,
        cell: CellId,
    },
}

/// A question of the editor to the kernel.
enum Question {
    Variables,
    /// The rows of a table from the row `first`. `is_new` is whether the user opens the table.
    Rows {
        name: String,
        first: usize,
        is_new: bool,
    },
    /// The page of a plot for the browser.
    Page,
}

/// A job for the kernel. The kernel receives the next one after the end of the last one.
enum Step {
    Run(Purpose, String),
    Ask(Question, String),
}

enum Current {
    Run(Purpose),
    Ask(Question),
}

/// A result that the user can point to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Cell(CellId),
    /// The results of a cell for all values of the last comparison.
    Compared(CellId),
    /// The output of the input with this number in the console.
    Console(u64),
}

/// How far the kernel is with its variables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    /// The list has them, or no kernel runs.
    Done,
    /// The kernel sends them after the current code.
    Pending,
    /// The kernel needed too much time.
    Failed,
}

/// Something that the user has asked for and that the kernel has sent now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival {
    Table,
    /// The output of a render that failed.
    Log,
    /// The output of an installation that failed.
    InstallLog,
    /// The kernel did not start, because Python does not have its package.
    NoKernel,
}

/// The renders of a document.
#[derive(Default)]
struct Renders {
    running: Option<Job>,
    /// The number of the last render.
    last: u64,
    /// The cells in the text at its start.
    cells: Vec<CellId>,
    /// The output of the last one that ended, and the path of the last page.
    log: String,
    page: Option<String>,
}

/// A table of the kernel, as far as it is loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub name: String,
    pub table: Table,
    /// The number of all rows.
    pub count: usize,
    /// Whether the kernel did not send the rows again after a run, because that took too long.
    pub is_old: bool,
}

impl Loaded {
    /// Whether the table has too many bytes for more rows.
    pub fn is_full(&self) -> bool {
        self.table.weight() >= FULL
    }

    /// Returns the first row of the next load.
    pub const fn next(&self) -> usize {
        if self.is_old { 0 } else { self.table.rows.len() }
    }
}

/// A file with its kernel and the results of its cells.
pub struct Desk {
    path: String,
    text: String,
    /// Whether the book has parsed the current text.
    is_read: bool,
    book: Book,
    start: Start,
    runner: Option<Box<dyn Runner>>,
    /// The environment for new code, and the one of the runner. A runner with another one continues
    /// until new code needs this one, because it has the values of the user.
    environment: Option<String>,
    runs_in: Option<String>,
    /// The number of kernels that were started. An event of an earlier one is ignored.
    kernels: u64,
    queue: VecDeque<Step>,
    /// The job of the kernel, whose number is `last`.
    current: Option<Current>,
    last: u64,
    shown: BTreeMap<Purpose, Shown>,
    folded: BTreeSet<CellId>,
    /// The last comparison.
    trials: Option<Trials>,
    /// The cell that runs, or else the one that ended last.
    latest: Option<CellId>,
    /// The inputs of the console with their numbers.
    inputs: Vec<(u64, String)>,
    /// Whether the kernel reads the variables after each run.
    is_watched: bool,
    /// Whether the variables can have changed since the kernel read them.
    is_behind: bool,
    /// The time until which the kernel can answer the current question.
    limit: Option<Instant>,
    /// The variables of the kernel, or `None` if it has not sent them.
    variables: Option<Vec<Variable>>,
    /// The number of variables that are not in the list.
    others: usize,
    table: Option<Loaded>,
    renders: Renders,
    /// The installation of the package of the kernel, and the output of the last one that ended.
    install: (Option<Job>, String),
    editor: UnboundedSender<FromPlugin>,
}

/// The outputs of a run.
#[derive(Default)]
struct Shown {
    contents: Contents,
    weight: usize,
    /// The time when the kernel sent the contents.
    time: Option<Instant>,
    /// Whether the contents are from an earlier run than the last one.
    is_leaving: bool,
}

/// The result of a cell in the current text.
pub struct CellResult<'a> {
    pub cell: CellId,
    /// The label of a cell in a document, or the title of a cell in a script.
    pub name: Option<&'a str>,
    /// The first line of the cell, counted from 0.
    pub line: usize,
    /// The start of the last line of the cell.
    pub position: u32,
    /// Whether a new run could have another result.
    pub is_old: bool,
    /// Whether the cell runs or waits for the kernel.
    pub runs: bool,
    pub is_folded: bool,
    pub contents: &'a Contents,
}

/// An input of the console with its output.
pub struct Entry<'a> {
    pub number: u64,
    pub code: &'a str,
    pub contents: Option<&'a Contents>,
}

impl Desk {
    pub fn new(
        format: Format,
        path: String,
        text: String,
        start: Start,
        editor: UnboundedSender<FromPlugin>,
    ) -> Self {
        Self {
            path,
            text,
            is_read: false,
            book: Book::new(format, ""),
            start,
            runner: None,
            environment: None,
            runs_in: None,
            kernels: 0,
            queue: VecDeque::new(),
            current: None,
            last: 0,
            shown: BTreeMap::new(),
            folded: BTreeSet::new(),
            trials: None,
            latest: None,
            inputs: Vec::new(),
            is_watched: false,
            is_behind: false,
            limit: None,
            variables: None,
            others: 0,
            table: None,
            renders: Renders::default(),
            install: (None, String::new()),
            editor,
        }
    }

    /// Changes the path for the next kernel.
    pub fn set_path(&mut self, path: String) {
        self.path = path;
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: String) {
        self.text = text;
        self.is_read = false;
    }

    /// Changes the environment for the next code.
    pub fn set_environment(&mut self, environment: Option<String>) {
        self.environment = environment;
    }

    fn read(&mut self) {
        if !mem::replace(&mut self.is_read, true) {
            self.book.update(&self.text);
            let has = |id: &CellId| self.book.has(*id);
            self.shown.retain(|purpose, _| match purpose {
                Purpose::Cell(id) | Purpose::Trial { cell: id, .. } => has(id),
                Purpose::Console(_) => true,
            });
            self.folded.retain(has);
        }
    }

    /// Returns the cell at a position.
    pub fn at(&mut self, position: u32) -> Option<CellId> {
        self.read();
        self.book.at(self.line_of(position))
    }

    fn line_of(&self, position: u32) -> usize {
        starts(&self.text).take_while(|start| *start <= position).count() - 1
    }

    /// Returns the position of the first line of a cell.
    pub fn start_of(&mut self, id: CellId) -> Option<u32> {
        self.read();
        let (_, cell) = self.book.cells().find(|(own, _)| *own == id)?;
        starts(&self.text).nth(cell.lines.start)
    }

    /// Runs a cell.
    pub fn run(&mut self, id: CellId) {
        self.read();
        self.ready();
        self.add(id);
        self.advance();
    }

    /// Runs all cells with an outdated or missing result, in the order of the text.
    pub fn run_outdated(&mut self) -> Result<(), String> {
        self.read();
        // This makes all results outdated.
        self.close_old_kernel();
        let due = self.book.due();
        if due.is_empty() {
            return Err("Every result is up to date".into());
        }
        self.ready();
        for id in due {
            self.add(id);
        }
        self.advance();
        Ok(())
    }

    /// Returns the name and the value of the parameter in the line of a position.
    pub fn parameter(&mut self, position: u32) -> Result<(String, String), String> {
        self.read();
        parameter_at(&self.book, self.line_of(position))
    }

    /// Runs the cells that depend on the parameter in the line of a position, once for each value.
    /// After that, they run with the value in the text again, so that the kernel has the state of the
    /// text.
    pub fn compare(&mut self, position: u32, values: &str) -> Result<(), String> {
        self.read();
        let line = self.line_of(position);
        let trials = Trials::new(&self.book, line, values, self.last + 1)?;
        self.ready();
        let is_trial = |purpose: &Purpose| matches!(purpose, Purpose::Trial { .. });
        self.queue.retain(|step| !matches!(step, Step::Run(purpose, _) if is_trial(purpose)));
        self.shown.retain(|purpose, _| !is_trial(purpose));
        for id in self.book.due() {
            self.add(id);
        }
        for value in 1..trials.values.len() {
            for &cell in &trials.cells {
                let known = self.book.cells().find(|(own, _)| *own == cell);
                let code = match known {
                    _ if cell == trials.cell => trials.code_for(value),
                    Some((_, known)) => known.code.clone(),
                    None => continue,
                };
                self.book.run_with(cell, code.clone());
                let purpose = Purpose::Trial { number: trials.number, value, cell };
                self.queue.push_back(Step::Run(purpose, code));
            }
        }
        for &cell in &trials.cells {
            self.add(cell);
        }
        self.trials = Some(trials);
        self.advance();
        Ok(())
    }

    /// Runs an input of the console.
    pub fn evaluate(&mut self, code: String) {
        self.ready();
        self.book.run_outside(&code);
        let number = self.inputs.last().map_or(1, |(number, _)| number + 1);
        self.queue.push_back(Step::Run(Purpose::Console(number), code.clone()));
        self.inputs.push((number, code));
        for (number, _) in self.inputs.drain(..self.inputs.len().saturating_sub(ENTRIES)) {
            self.shown.remove(&Purpose::Console(number));
        }
        self.advance();
    }

    /// Reads the variables of the kernel now and after each run, or stops that.
    pub fn watch(&mut self, is_on: bool) {
        if self.is_watched != is_on {
            (self.is_watched, self.is_behind) = (is_on, true);
            self.advance();
        }
    }

    /// Loads the next rows of a table that the user opens.
    pub fn load(&mut self, name: String, first: usize) -> Result<(), String> {
        if self.runner.is_none() {
            return Err("The kernel is not running".into());
        }
        self.ask_for_rows(name, first, true);
        self.advance();
        Ok(())
    }

    fn ask_for_rows(&mut self, name: String, first: usize, is_new: bool) {
        let expression = probe::table(&name, first, ROWS, WIDEST, LOAD);
        self.queue.push_back(Step::Ask(Question::Rows { name, first, is_new }, expression));
    }

    /// Opens the pages of a result in the browser, and returns whether it has any. The kernel makes the
    /// ones of the plots.
    pub fn browse(&mut self, source: Source) -> bool {
        let last = self.trials.as_ref().map(|trials| trials.number);
        let is_own = |purpose: Purpose| match (source, purpose) {
            (Source::Cell(id), Purpose::Cell(own)) => id == own,
            (Source::Compared(id), Purpose::Trial { number, cell, .. }) => {
                id == cell && Some(number) == last
            }
            (Source::Console(number), Purpose::Console(own)) => number == own,
            _ => false,
        };
        let shown = self.shown.iter().filter(|(purpose, _)| is_own(**purpose));
        let pages = shown.flat_map(|(_, shown)| &shown.contents.parts).filter_map(|part| {
            if let Part::Page(_, page) = part { Some(page.clone()) } else { None }
        });
        let pages: Vec<_> = pages.collect();
        let has_pages = !pages.is_empty();
        for page in pages {
            match page {
                Page::Html(html) => {
                    let start = "<!doctype html>\n<meta charset=\"utf-8\">\n";
                    self.open(PageFormat::Html, format!("{start}{html}\n").into());
                }
                Page::Plot(kind, data) => {
                    self.ready();
                    self.queue.push_back(Step::Ask(Question::Page, probe::plot(kind, &data)));
                }
            }
        }
        self.advance();
        has_pages
    }

    /// Opens a page in the browser.
    fn open(&self, format: PageFormat, content: Vec<u8>) {
        if content.len() > LARGEST_PAGE {
            let [most, size] = [LARGEST_PAGE, content.len()].map(|size| size.div_ceil(MEGABYTE));
            self.say(format!(
                "The browser gets pages of up to {most} MiB, and this has {size} MiB"
            ));
        } else {
            let _ = self.editor.send(FromPlugin::OpenPage { format, content });
        }
    }

    /// Renders the document. `start` starts the render with this number.
    pub fn render(&mut self, start: impl FnOnce(u64, &str) -> Job) -> Result<(), String> {
        let name = path::name(&self.path);
        if self.is_rendering() {
            return Err(format!("{name} is already being rendered"));
        }
        self.say(format!("Rendering {name}"));
        self.read();
        self.renders.cells = self.book.cells().map(|(id, _)| id).collect();
        self.renders.last += 1;
        self.renders.running = Some(start(self.renders.last, &self.path));
        Ok(())
    }

    const fn is_rendering(&self) -> bool {
        self.renders.running.is_some()
    }

    /// Returns the reason to ask before the window closes.
    pub fn unfinished(&self) -> Option<String> {
        if self.is_installing() {
            return Some(format!("{PACKAGE} is being installed"));
        }
        self.is_rendering().then(|| format!("{} is being rendered", path::name(&self.path)))
    }

    /// Handles the end of the render with this number.
    pub fn finish_render(&mut self, number: u64, rendered: Rendered) -> Option<Arrival> {
        let running = self.renders.running.take_if(|_| self.renders.last == number)?;
        let name = path::name(&self.path);
        if running.is_stopped() {
            self.say(format!("The render of {name} was stopped"));
            return None;
        }
        let Rendered { is_done, page, log, digests } = rendered;
        self.renders.log = log;
        if !is_done {
            self.say(format!("{name} was not rendered"));
            return Some(Arrival::Log);
        }
        let done = format!("Rendered {}", page.as_deref().unwrap_or(name));
        self.renders.page = page;
        let different = digests.and_then(|digests| self.different(&digests));
        self.say(match different {
            None => done,
            Some(cells) if cells.is_empty() => format!("{done}, with the results on the screen"),
            Some(cells) => format!("{done}. Other results than here: {}", cells.join(", ")),
        });
        None
    }

    /// Returns the names of the cells with another result in the render than on the screen, or `None` if
    /// this is unknown, because the notebook of the render does not have the same cells.
    fn different(&mut self, digests: &[u64]) -> Option<Vec<String>> {
        self.read();
        let cells = &self.renders.cells;
        if cells.len() != digests.len() {
            return None;
        }
        let digests: BTreeMap<_, _> = cells.iter().zip(digests).collect();
        let is_different = |id: &CellId| {
            let own = self.shown.get(&Purpose::Cell(*id)).map(|own| own.contents.digest);
            // A note of the editor does not have a digest.
            own.is_some_and(|own| own != 0 && digests.get(id).is_some_and(|other| **other != own))
        };
        let cells = self.book.cells().filter(|(id, cell)| cell.is_on && is_different(id));
        let name = |cell: &Cell| {
            cell.name.clone().unwrap_or_else(|| format!("line {}", cell.lines.start + 1))
        };
        Some(cells.map(|(_, cell)| name(cell)).collect())
    }

    /// Starts to install the package of the kernel.
    pub fn install(&mut self, job: Job) {
        self.say(format!("Installing {PACKAGE}"));
        self.install.0 = Some(job);
    }

    pub const fn is_installing(&self) -> bool {
        self.install.0.is_some()
    }

    pub fn finish_install(&mut self, Ended { is_done, log }: Ended) -> Option<Arrival> {
        let job = self.install.0.take()?;
        self.install.1 = log;
        let (text, arrival) = if job.is_stopped() {
            (format!("The installation of {PACKAGE} was stopped"), None)
        } else if is_done {
            (format!("Installed {PACKAGE}. Run the cell again"), None)
        } else {
            (format!("{PACKAGE} was not installed"), Some(Arrival::InstallLog))
        };
        self.say(text);
        arrival
    }

    /// Returns the output of the last installation.
    pub fn install_log(&self) -> &str {
        &self.install.1
    }

    /// Returns the output of the last render.
    pub fn log(&self) -> &str {
        &self.renders.log
    }

    /// Returns the folder of the document and the path of its rendered page from there.
    pub fn page(&self) -> Option<(&str, &str)> {
        Some((self.folder(), self.renders.page.as_deref()?))
    }

    fn folder(&self) -> &str {
        path::parent(&self.path).unwrap_or(&self.path)
    }

    /// Interrupts the kernel, drops everything in the queue, and stops the render and the installation.
    pub fn stop(&mut self) -> Result<(), String> {
        let jobs = [&mut self.renders.running, &mut self.install.0];
        if jobs.iter().any(|job| job.is_some()) {
            jobs.into_iter().flatten().for_each(Job::stop);
        } else if self.current.is_none() && self.queue.is_empty() {
            return Err("No cell is running".into());
        }
        self.drop_runs(|_| true);
        self.queue.clear();
        if let (Some(_), Some(runner)) = (&self.current, &self.runner) {
            runner.interrupt();
        }
        Ok(())
    }

    /// Stops the kernel, so that the next code starts a new one.
    pub fn restart(&mut self) -> Result<(), String> {
        self.runner.take().ok_or("The kernel is not running")?;
        self.lose_kernel(End::Lost);
        Ok(())
    }

    /// Folds the result of a cell, or shows it again.
    pub fn fold(&mut self, id: CellId) -> Result<(), String> {
        let shown = self.shown.get(&Purpose::Cell(id));
        if shown.is_none_or(|shown| shown.contents.parts.is_empty()) {
            return Err(NOT_FOLDED.into());
        }
        if !self.folded.remove(&id) {
            self.folded.insert(id);
        }
        Ok(())
    }

    /// Whether something that the user has asked for runs or waits for the kernel.
    pub fn runs(&self) -> bool {
        let is_wanted = |question: &Question| {
            matches!(question, Question::Rows { is_new: true, .. } | Question::Page)
        };
        let is_asked = |step: &Step| matches!(step, Step::Ask(question, _) if is_wanted(question));
        self.is_rendering()
            || self.is_installing()
            || self.purposes().next().is_some()
            || matches!(&self.current, Some(Current::Ask(question)) if is_wanted(question))
            || self.queue.iter().any(is_asked)
    }

    /// Returns the purposes of the running and the waiting code.
    fn purposes(&self) -> impl Iterator<Item = Purpose> {
        let current = match &self.current {
            Some(Current::Run(purpose)) => Some(*purpose),
            _ => None,
        };
        let waiting = self.queue.iter().filter_map(|step| match step {
            Step::Run(purpose, _) => Some(*purpose),
            Step::Ask(..) => None,
        });
        current.into_iter().chain(waiting)
    }

    /// Starts a kernel for new code, unless one runs in the environment of the project.
    fn ready(&mut self) {
        self.close_old_kernel();
        if self.runner.is_none() {
            self.kernels += 1;
            self.runner = Some((self.start)(self.kernels, self.folder()));
            self.runs_in.clone_from(&self.environment);
        }
    }

    /// Stops a kernel with another environment than the one of the project now.
    fn close_old_kernel(&mut self) {
        if self.runs_in != self.environment && self.runner.take().is_some() {
            self.lose_kernel(End::Lost);
        }
    }

    /// Adds a cell to the end of the queue.
    fn add(&mut self, id: CellId) {
        let cell = self.book.cells().find(|(own, _)| *own == id);
        let Some(code) = cell.map(|(_, cell)| cell.code.clone()) else { return };
        self.book.run(id);
        self.shown.entry(Purpose::Cell(id)).or_default().is_leaving = true;
        self.queue.push_back(Step::Run(Purpose::Cell(id), code));
    }

    /// Sends the next job in the queue to the kernel.
    fn advance(&mut self) {
        if self.current.is_some() || self.runner.is_none() {
            return;
        }
        if self.queue.is_empty() && self.is_watched && mem::take(&mut self.is_behind) {
            self.queue.push_back(Step::Ask(Question::Variables, probe::variables()));
        }
        if let Some(Step::Run(Purpose::Trial { .. }, _)) = self.queue.front() {
            self.keep_own_results();
        }
        let (Some(runner), Some(step)) = (&self.runner, self.queue.pop_front()) else { return };
        self.last += 1;
        self.current = Some(match step {
            Step::Run(purpose, code) => {
                runner.run(self.last, &runnable(&code));
                self.is_behind = true;
                if let Purpose::Cell(id) = purpose {
                    self.latest = Some(id);
                }
                Current::Run(purpose)
            }
            Step::Ask(question, expression) => {
                runner.ask(self.last, &expression);
                let is_limited =
                    matches!(question, Question::Variables | Question::Rows { is_new: false, .. });
                self.limit = is_limited.then(|| Instant::now() + SLOW);
                Current::Ask(question)
            }
        });
    }

    /// Copies the results on the screen to the comparison as the ones for the value in the text, before
    /// the first run with another value.
    fn keep_own_results(&mut self) {
        let Some(trials) = self.trials.as_mut() else { return };
        if mem::replace(&mut trials.has_own, true) {
            return;
        }
        for &cell in &trials.affected {
            if let Some(Shown { contents, weight, .. }) = self.shown.get(&Purpose::Cell(cell)) {
                let (contents, time) = (contents.clone(), Some(Instant::now()));
                let own = Shown { contents, weight: *weight, time, is_leaving: false };
                self.shown.insert(Purpose::Trial { number: trials.number, value: 0, cell }, own);
            }
        }
    }

    /// Whether a run belongs to an earlier comparison than the last one.
    fn is_past(&self, purpose: Purpose) -> bool {
        let last = self.trials.as_ref().map(|trials| trials.number);
        matches!(purpose, Purpose::Trial { number, .. } if Some(number) != last)
    }

    /// Returns the time when [`Self::check_limit`] has something to do.
    pub const fn limit(&self) -> Option<Instant> {
        self.limit
    }

    /// Interrupts the kernel if it needs too much time for a question. The variables are unknown then,
    /// and are read again after the next run. The rows of a table stay as they are.
    pub fn check_limit(&mut self, now: Instant) {
        if self.limit.take_if(|limit| *limit <= now).is_some()
            && let Some(runner) = &self.runner
        {
            runner.interrupt();
            let is_table = matches!(self.current, Some(Current::Ask(Question::Rows { .. })));
            let thing = if is_table { "table" } else { "variables" };
            self.say(format!("Reading the {thing} took too long"));
        }
    }

    /// Drops some runs in the queue.
    fn drop_runs(&mut self, is_dropped: impl Fn(Purpose) -> bool) {
        let mut dropped = Vec::new();
        self.queue.retain(|step| match step {
            Step::Run(purpose, _) if is_dropped(*purpose) => {
                dropped.push(*purpose);
                false
            }
            _ => true,
        });
        for purpose in dropped {
            self.finish(purpose, End::Skipped);
        }
    }

    /// Handles an event of the kernel with this number.
    pub fn hear(&mut self, kernel: u64, told: Told) -> Option<Arrival> {
        if kernel != self.kernels || self.runner.is_none() {
            return None;
        }
        let mut arrival = None;
        match told {
            Told::Outputs(run, outputs) if run == self.last => {
                if let Some(Current::Run(purpose)) = self.current
                    && !self.is_past(purpose)
                {
                    let contents = Contents::new(&outputs);
                    let (weight, time) = (contents.weight(), Some(Instant::now()));
                    let shown = Shown { contents, weight, time, is_leaving: false };
                    self.shown.insert(purpose, shown);
                }
            }
            Told::Done { run, end, .. } if run == self.last => {
                if let Some(Current::Run(purpose)) = self.current.take() {
                    self.finish(purpose, end);
                    if end == End::Failed {
                        self.drop_after(purpose);
                    }
                }
            }
            Told::Answered(run, answer) if run == self.last => {
                self.limit = None;
                if let Some(Current::Ask(question)) = self.current.take() {
                    arrival = self.answer(question, probe::result(answer));
                }
            }
            Told::Notice(text) => self.say(text),
            Told::Stopped(stop) => {
                self.runner = None;
                // Code that was sent after the end of the kernel did not run.
                self.lose_kernel(End::Skipped);
                if stop == Stop::NoKernel {
                    arrival = Some(Arrival::NoKernel);
                } else {
                    self.explain(stop);
                }
            }
            _ => {}
        }
        self.advance();
        arrival
    }

    /// Drops the code in the queue that does not make sense after an error.
    fn drop_after(&mut self, failed: Purpose) {
        match failed {
            Purpose::Cell(_) => self.drop_runs(|own| !matches!(own, Purpose::Console(_))),
            Purpose::Trial { value, .. } => {
                let is_same =
                    |own| matches!(own, Purpose::Trial { value: own, .. } if own == value);
                self.drop_runs(is_same);
            }
            Purpose::Console(_) => {}
        }
    }

    /// Handles the answer of the kernel to a question.
    fn answer(&mut self, question: Question, answer: Result<Value, String>) -> Option<Arrival> {
        match question {
            Question::Variables => {
                (self.variables, self.others) = answer.map_or((None, 0), |value| {
                    let (variables, others) = probe::read_variables(&value);
                    (Some(variables), others)
                });
                let is_known = self.variables.is_some();
                // The run can have changed the table. After a run in the queue, this happens again.
                let is_last = self.purposes().next().is_none();
                let table = self.table.as_mut()?;
                table.is_old |= !is_known;
                if !table.is_old && is_last {
                    let name = table.name.clone();
                    self.ask_for_rows(name, 0, false);
                }
                None
            }
            Question::Rows { name, first, is_new } => {
                let known = self.table.as_mut().filter(|own| own.name == name);
                let (mut table, count) = match answer {
                    Ok(value) => probe::read_rows(&value),
                    Err(reason) => {
                        let is_interrupted = reason.starts_with(INTERRUPTED);
                        match known {
                            _ if is_new && is_interrupted => {
                                self.say(format!("Reading {name} was interrupted"));
                            }
                            _ if is_new => self.say(reason),
                            Some(known) if is_interrupted => known.is_old = true,
                            // The code can have deleted the variable.
                            Some(_) => self.table = None,
                            None => {}
                        }
                        return None;
                    }
                };
                if first > 0 {
                    // Another run can have replaced the rows before these ones.
                    let known = known.filter(|own| own.next() == first)?;
                    known.table.rows.append(&mut table.rows);
                    known.count = count;
                    return None;
                }
                // The user can have closed the table.
                if is_new || known.is_some() {
                    self.table = Some(Loaded { name, table, count, is_old: false });
                }
                is_new.then_some(Arrival::Table)
            }
            Question::Page => {
                match answer {
                    Ok(page) => {
                        let page = page.as_str().unwrap_or_default();
                        self.open(PageFormat::Html, page.into());
                    }
                    Err(reason) if reason.starts_with(INTERRUPTED) => {
                        self.say("The page was interrupted");
                    }
                    Err(reason) => self.say(reason),
                }
                None
            }
        }
    }

    /// Updates the state after the end of the kernel. `end` is the one of the running code.
    fn lose_kernel(&mut self, end: End) {
        if let Some(Current::Run(purpose)) = self.current.take() {
            self.finish(purpose, end);
        }
        self.limit = None;
        self.drop_runs(|_| true);
        self.queue.clear();
        self.book.restart();
        (self.variables, self.others, self.table) = (None, 0, None);
    }

    fn finish(&mut self, purpose: Purpose, end: End) {
        if self.is_past(purpose) {
            return;
        }
        let shown = self.shown.entry(purpose).or_default();
        let Purpose::Cell(id) = purpose else {
            match end {
                End::Finished | End::Failed => {}
                End::Skipped => {
                    // The rest of a comparison stays empty.
                    if let Purpose::Console(_) = purpose {
                        shown.contents = Contents::note("This code did not run");
                    }
                }
                End::Lost => shown.contents.parts.extend(Contents::note(LOST).parts),
            }
            return;
        };
        if end == End::Skipped {
            // An earlier result stays, as an outdated one.
            if shown.contents.parts.is_empty() {
                shown.contents = Contents::note(SKIPPED);
            }
            return self.book.fail(id);
        }
        if shown.is_leaving {
            *shown = Shown::default();
        }
        if end == End::Lost {
            shown.contents.parts.extend(Contents::note(LOST).parts);
        }
        if end != End::Finished {
            self.book.fail(id);
        }
    }

    fn say(&self, text: impl Into<String>) {
        let _ = self.editor.send(FromPlugin::Say(text.into()));
    }

    fn explain(&self, stop: Stop) {
        self.say(match stop {
            // The plugin can offer to install the package.
            Stop::Closed | Stop::NoKernel => return,
            Stop::Refused(reason) => reason,
            Stop::NoPython => {
                "This project does not have an environment with Python. Create one, or \
                               select one with M-x select-environment"
                    .into()
            }
            Stop::Ended(words) => format!("The kernel ended: {words}"),
        });
    }

    /// Returns the results of the cells, in the order of the text.
    pub fn results(&mut self) -> Vec<CellResult<'_>> {
        // Without a result, a file is not parsed again after each edit.
        if !self.shown.keys().any(|purpose| matches!(purpose, Purpose::Cell(_))) {
            return Vec::new();
        }
        self.read();
        let starts: Vec<_> = starts(&self.text).collect();
        let cells = self.book.cells().zip(self.book.statuses());
        let results = cells.filter_map(|((id, cell), (_, status))| {
            let Shown { contents, is_leaving, .. } = self.shown.get(&Purpose::Cell(id))?;
            Some(CellResult {
                cell: id,
                name: cell.name.as_deref(),
                line: cell.lines.start,
                position: starts.get(cell.lines.end - 1).copied()?,
                is_old: status == Status::Old || *is_leaving,
                runs: self.purposes().any(|purpose| purpose == Purpose::Cell(id)),
                is_folded: self.folded.contains(&id),
                contents,
            })
        });
        results.collect()
    }

    /// Returns the start of each cell that runs or waits, in the order of the text, and whether it is the
    /// one that runs.
    pub fn busy(&mut self) -> Vec<(u32, bool)> {
        let cell = |purpose| match purpose {
            Purpose::Cell(id) => Some(id),
            Purpose::Console(_) | Purpose::Trial { .. } => None,
        };
        let busy: Vec<_> = self.purposes().filter_map(cell).collect();
        // Without such a cell, a file is not parsed again after each edit.
        if busy.is_empty() {
            return Vec::new();
        }
        self.read();
        let current = match self.current {
            Some(Current::Run(purpose)) => cell(purpose),
            _ => None,
        };
        let starts: Vec<_> = starts(&self.text).collect();
        let cells = self.book.cells().filter(|(id, _)| busy.contains(id));
        cells
            .filter_map(|(id, cell)| Some((*starts.get(cell.lines.start)?, Some(id) == current)))
            .collect()
    }

    /// Returns the results of the last comparison.
    pub fn comparison(&mut self) -> Option<Comparison<'_>> {
        self.read();
        let Trials { number, name, values, affected, .. } = self.trials.as_ref()?;
        let is_own =
            |purpose| matches!(purpose, Purpose::Trial { number: own, .. } if own == *number);
        let cells = self.book.cells().filter(|(id, _)| affected.contains(id));
        let cells = cells.map(|(cell, known)| {
            let result = |value| {
                let shown = self.shown.get(&Purpose::Trial { number: *number, value, cell })?;
                Some(&shown.contents)
            };
            let results = (0..values.len()).map(result).collect();
            let (name, line) = (known.name.as_deref(), known.lines.start);
            Compared { cell, name, line, results }
        });
        let has_output = |cell: &Compared<'_>| {
            cell.results.iter().flatten().any(|contents| !contents.parts.is_empty())
        };
        let (runs, cells) = (self.purposes().any(is_own), cells.filter(has_output).collect());
        Some(Comparison { name, values, runs, cells })
    }

    pub const fn has_comparison(&self) -> bool {
        self.trials.is_some()
    }

    pub const fn latest(&self) -> Option<CellId> {
        self.latest
    }

    /// Returns the inputs of the console, from the first to the last one.
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = Entry<'_>> {
        self.inputs.iter().map(|(number, code)| Entry {
            number: *number,
            code,
            contents: self.shown.get(&Purpose::Console(*number)).map(|shown| &shown.contents),
        })
    }

    /// Returns whether the list of variables is up to date.
    pub fn reading(&self) -> Reading {
        let is_asked = matches!(&self.current, Some(Current::Ask(Question::Variables)))
            || self.queue.iter().any(|step| matches!(step, Step::Ask(Question::Variables, _)));
        if self.variables.is_some() || self.runner.is_none() {
            Reading::Done
        } else if self.is_behind || is_asked {
            Reading::Pending
        } else {
            Reading::Failed
        }
    }

    pub fn variables(&self) -> &[Variable] {
        self.variables.as_deref().unwrap_or_default()
    }

    /// Returns the number of variables that are not in the list.
    pub const fn others(&self) -> usize {
        self.others
    }

    pub const fn table(&self) -> Option<&Loaded> {
        self.table.as_ref()
    }

    /// Drops the table, which the kernel then does not read again.
    pub fn close_table(&mut self) {
        self.table = None;
    }

    /// Whether some code has run, so that the kernel can have variables.
    pub fn has_run(&self) -> bool {
        !self.shown.is_empty()
    }

    /// Returns the pictures of all results.
    pub fn pictures(&self) -> impl Iterator<Item = PictureId> {
        self.shown.values().flat_map(|shown| &shown.contents.parts).filter_map(|part| match part {
            Part::Picture(picture) => Some(picture.id),
            _ => None,
        })
    }

    /// Returns the oldest result that needs memory, and its time. The one of the running code does not
    /// count, because the kernel sends it again.
    fn oldest(&self) -> Option<(Instant, Purpose)> {
        let is_running =
            |own: &Purpose| matches!(&self.current, Some(Current::Run(purpose)) if purpose == own);
        let others = self.shown.iter().filter(|(own, shown)| shown.weight > 0 && !is_running(own));
        others.filter_map(|(purpose, shown)| Some((shown.time?, *purpose))).min()
    }
}

/// Removes the oldest results until all others together need at most `most` bytes. The editor keeps the
/// results of cells that were removed from the text, because the user can undo that. Returns whether
/// this removed a result.
pub fn limit<'a>(desks: impl Iterator<Item = &'a mut Desk>, most: usize) -> bool {
    let mut desks: Vec<_> = desks.collect();
    let mut is_changed = false;
    loop {
        let shown = desks.iter().flat_map(|desk| desk.shown.values());
        if shown.map(|shown| shown.weight).sum::<usize>() <= most {
            return is_changed;
        }
        let oldest = desks.iter_mut().filter_map(|desk| Some((desk.oldest()?, desk)));
        let Some(((_, id), desk)) = oldest.min_by_key(|(oldest, _)| *oldest) else {
            return is_changed;
        };
        is_changed = true;
        if let Some(shown) = desk.shown.get_mut(&id) {
            let is_cell = matches!(id, Purpose::Cell(_));
            let rest = if is_cell { ". Run the cell again to see it" } else { "" };
            shown.contents.parts = Contents::note(format!("{REMOVED}{rest}")).parts;
            (shown.weight, shown.time) = (0, None);
        }
    }
}

/// Returns the positions of the first characters of all lines.
fn starts(text: &str) -> impl Iterator<Item = u32> {
    let breaks = (1..).zip(text.chars()).filter(|(_, character)| *character == '\n');
    [0].into_iter().chain(breaks.map(|(next, _)| next))
}

#[cfg(test)]
mod tests;
