use std::collections::BTreeMap;
use std::iter;
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};

use text_editor_cells::{Book, CellId, Status};
use text_editor_kernel::{End, Kernel, Launch, Stop, Told, find};
use text_editor_protocol::{Answer, CellResult, Event, FileId, Problem, ResultLine};
use text_editor_text::{Change, Side, Text};

use super::Document;
use super::lines::{lines, note};
use crate::later::Later;
use crate::outlet::Tell;

pub enum Job {
    Edit(Change),
    /// Runs the cell at a position.
    Run(usize, Later),
    /// Stops the cell that runs, and those that wait.
    Stop,
    Told(Told),
    Close,
}

/// Runs code, one piece after the other, and tells about it with `Job::Told`.
trait Runner: Send {
    fn run(&self, number: u64, code: &str);
    fn interrupt(&self);
    /// Ends it and waits until it is gone.
    fn close(self: Box<Self>);
}

impl Runner for Kernel {
    fn run(&self, number: u64, code: &str) {
        self.run(number, code);
    }

    fn interrupt(&self) {
        self.interrupt();
    }

    fn close(self: Box<Self>) {
        (*self).close();
    }
}

type Start = Box<dyn Fn(Sender<Job>) -> Result<Box<dyn Runner>, String> + Send>;

/// Starts kernels in the folder of a document.
fn kernel(folder: PathBuf, program: String) -> Start {
    Box::new(move |jobs| {
        let launch = find(None, Path::new(&program), &[])?;
        let launch = Launch { folder: Some(folder.clone()), ..launch };
        let tell = move |told| {
            let _ = jobs.send(Job::Told(told));
        };
        Ok(Box::new(Kernel::start(launch, tell)))
    })
}

/// What a cell shows.
#[derive(Default)]
struct Shown {
    lines: Vec<ResultLine>,
    /// The lines are from the run before the one that goes on.
    is_leaving: bool,
}

/// One document with its kernel and what its cells have given.
pub struct Desk {
    file: FileId,
    text: Text,
    edits: u64,
    /// The book knows the text of today.
    is_read: bool,
    book: Book,
    program: String,
    start: Start,
    runner: Option<Box<dyn Runner>>,
    /// The cells of the runs that are not over, by the number of the run.
    runs: BTreeMap<u64, CellId>,
    /// The number of the last run.
    last: u64,
    shown: BTreeMap<CellId, Shown>,
    /// What the window knows.
    told: Vec<CellResult>,
    jobs: Sender<Job>,
    tell: Tell,
}

impl Desk {
    pub fn new(file: FileId, document: Document, jobs: Sender<Job>, tell: Tell) -> Self {
        let Document { format, folder, text, edits, program } = document;
        Self {
            file,
            edits,
            is_read: true,
            book: Book::new(format, &text.to_string()),
            text,
            start: kernel(folder, program.clone()),
            program,
            runner: None,
            runs: BTreeMap::new(),
            last: 0,
            shown: BTreeMap::new(),
            told: Vec::new(),
            jobs,
            tell,
        }
    }

    pub fn live(mut self, jobs: &Receiver<Job>) {
        while let Ok(job) = jobs.recv() {
            // The window needs one state after many letters, and not each one.
            for job in iter::once(job).chain(jobs.try_iter()) {
                if !self.work(job) {
                    self.end();
                    return;
                }
            }
            self.show();
        }
    }

    /// Does a job, and says whether the document stays open.
    fn work(&mut self, job: Job) -> bool {
        match job {
            Job::Edit(change) => {
                let _ = change.apply(&mut self.text);
                self.edits += 1;
                self.is_read = false;
                for result in &mut self.told {
                    result.position = change.map(result.position, Side::After);
                }
            }
            Job::Run(position, later) => later.answer(self.run(position)),
            Job::Stop => {
                if let Some(runner) = &self.runner {
                    runner.interrupt();
                }
            }
            Job::Told(told) => self.hear(told),
            Job::Close => return false,
        }
        true
    }

    fn end(mut self) {
        (self.tell)(Event::Results { file: self.file, edits: self.edits, results: Vec::new() });
        if let Some(runner) = self.runner.take() {
            runner.close();
        }
    }

    fn read(&mut self) {
        if !mem::replace(&mut self.is_read, true) {
            self.book.update(&self.text.to_string());
        }
    }

    fn run(&mut self, position: usize) -> Result<Answer, Problem> {
        self.read();
        let id = self.book.at(self.text.place(position).line).ok_or(Problem::NoCell)?;
        let cell = self.book.cells().find(|(own, _)| *own == id);
        let code = cell.map(|(_, cell)| cell.code.clone()).ok_or(Problem::NoCell)?;
        let runner = match self.runner.take() {
            Some(runner) => runner,
            None => (self.start)(self.jobs.clone()).map_err(Problem::System)?,
        };
        self.last += 1;
        runner.run(self.last, &code);
        self.runner = Some(runner);
        self.book.run(id);
        self.runs.insert(self.last, id);
        self.shown.entry(id).or_default().is_leaving = true;
        Ok(Answer::Done)
    }

    fn hear(&mut self, told: Told) {
        match told {
            Told::Ready { .. } => {}
            Told::Started(run) => {
                if let Some(shown) = self.shown_by(run) {
                    shown.is_leaving = true;
                }
            }
            Told::Outputs(run, outputs) => {
                if let Some(shown) = self.shown_by(run) {
                    *shown = Shown { lines: lines(&outputs), is_leaving: false };
                }
            }
            Told::Done { run, end, .. } => self.finish(run, end),
            Told::Notice(text) => (self.tell)(Event::Notice(text)),
            Told::Stopped(stop) => {
                // Code that was on its way to the kernel did not get there.
                for run in self.runs.keys().copied().collect::<Vec<_>>() {
                    self.finish(run, End::Skipped);
                }
                self.runner = None;
                self.book.restart();
                self.explain(&stop);
            }
        }
    }

    fn shown_by(&mut self, run: u64) -> Option<&mut Shown> {
        self.shown.get_mut(self.runs.get(&run)?)
    }

    fn finish(&mut self, run: u64, end: End) {
        let Some(id) = self.runs.remove(&run) else { return };
        let shown = self.shown.entry(id).or_default();
        if mem::take(&mut shown.is_leaving) {
            shown.lines.clear();
        }
        match end {
            End::Finished => return,
            End::Failed => {}
            End::Skipped => shown.lines = vec![note("This cell did not run")],
            End::Lost => shown.lines.push(note("The kernel ended here")),
        }
        self.book.fail(id);
    }

    fn explain(&self, stop: &Stop) {
        let program = &self.program;
        let notice = match stop {
            Stop::Closed => return,
            Stop::NoKernel => format!(
                "{program} has no ipykernel, which runs the cells. Add it to the project, for example with uv add --dev ipykernel"
            ),
            Stop::Ended(words) => {
                let last = words.lines().rfind(|line| !line.trim().is_empty());
                last.map_or("The kernel ended".into(), |last| format!("The kernel ended: {last}"))
            }
        };
        (self.tell)(Event::Notice(notice));
    }

    /// Tells the window what the cells show, if it does not know it yet.
    fn show(&mut self) {
        self.read();
        let mut results = Vec::new();
        for ((id, cell), (_, status)) in self.book.cells().zip(self.book.statuses()) {
            let Some(shown) = self.shown.get(&id) else { continue };
            results.push(CellResult {
                position: self.text.line_start(cell.lines.end - 1),
                is_old: status == Status::Old || shown.is_leaving,
                runs: self.runs.values().any(|running| *running == id),
                lines: shown.lines.clone(),
            });
        }
        if results != self.told {
            self.told.clone_from(&results);
            (self.tell)(Event::Results { file: self.file, edits: self.edits, results });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};

    use text_editor_cells::Format;
    use text_editor_kernel::Output;
    use text_editor_protocol::{FromHost, Reply};
    use text_editor_text::Edit;

    use super::*;

    const DOCUMENT: &str = "Hi\n```{python}\na = 1\n```\n\n```{python}\nprint(a)\n```\n";
    /// Where the last lines of the two cells start.
    const PLACES: [usize; 2] = [21, 47];

    /// A runner that only notes what it gets.
    struct Fake(Arc<Mutex<Vec<String>>>);

    impl Runner for Fake {
        fn run(&self, number: u64, code: &str) {
            self.0.lock().unwrap().push(format!("{number} {}", code.trim()));
        }

        fn interrupt(&self) {
            self.0.lock().unwrap().push("interrupt".into());
        }

        fn close(self: Box<Self>) {
            self.0.lock().unwrap().push("close".into());
        }
    }

    struct Try {
        desk: Desk,
        log: Arc<Mutex<Vec<String>>>,
        events: Receiver<Event>,
    }

    impl Try {
        fn new() -> Self {
            let (sender, events) = channel();
            let sender = Mutex::new(sender);
            let tell: Tell = Arc::new(move |event| sender.lock().unwrap().send(event).unwrap());
            let document = Document {
                format: Format::Quarto,
                folder: "/a".into(),
                text: Text::from(DOCUMENT),
                edits: 5,
                program: "python3".into(),
            };
            let log = Arc::<Mutex<Vec<String>>>::default();
            let mut desk = Desk::new(FileId(1), document, channel().0, tell);
            let own = Arc::clone(&log);
            desk.start = Box::new(move |_| {
                own.lock().unwrap().push("start".into());
                Ok(Box::new(Fake(Arc::clone(&own))))
            });
            Self { desk, log, events }
        }

        fn run(&mut self, position: usize) -> Result<Answer, Problem> {
            let (sender, answers) = channel();
            assert!(self.desk.work(Job::Run(position, Later::new(1, sender))));
            let FromHost::Reply(Reply { result, .. }) = answers.recv().unwrap() else { panic!() };
            result
        }

        fn hear(&mut self, told: Told) {
            assert!(self.desk.work(Job::Told(told)));
        }

        fn print(&mut self, run: u64, text: &str) {
            let output = Output::Text { text: text.into(), is_error: false, lost: 0 };
            self.hear(Told::Outputs(run, vec![output]));
        }

        fn done(&mut self, run: u64, end: End) {
            self.hear(Told::Done { run, end, time: std::time::Duration::ZERO });
        }

        fn write(&mut self, position: usize, text: &str) {
            let change = Change::new(vec![Edit { range: position..position, text: text.into() }]);
            assert!(self.desk.work(Job::Edit(change.unwrap())));
        }

        /// What the window learns now: the place of each result, its state and its lines.
        fn shown(&mut self) -> Option<Vec<(usize, String)>> {
            self.desk.show();
            let results = self.events.try_iter().filter_map(|event| match event {
                Event::Results { file: FileId(1), edits, results } => {
                    assert_eq!(edits, self.desk.edits);
                    Some(results)
                }
                _ => None,
            });
            let state = |result: CellResult| {
                let old = if result.is_old { "old " } else { "" };
                let runs = if result.runs { "runs " } else { "" };
                let lines = result.lines.iter().map(|line| line.text.as_str());
                let lines = lines.collect::<Vec<_>>().join("|");
                (result.position, format!("{old}{runs}{lines}").trim().to_owned())
            };
            results.last().map(|results| results.into_iter().map(state).collect())
        }

        fn notices(&self) -> Vec<String> {
            let notices = self.events.try_iter().filter_map(|event| match event {
                Event::Notice(notice) => Some(notice),
                _ => None,
            });
            notices.collect()
        }

        fn log(&self) -> Vec<String> {
            mem::take(&mut self.log.lock().unwrap())
        }
    }

    fn at(place: usize, state: &str) -> (usize, String) {
        (place, state.to_owned())
    }

    #[test]
    fn a_cell_shows_what_it_gives_at_its_last_line() {
        let mut desk = Try::new();
        let [first, second] = PLACES;
        assert_eq!(desk.run(first - 3), Ok(Answer::Done));
        assert_eq!(desk.run(second), Ok(Answer::Done));
        assert_eq!(desk.log(), ["start", "1 a = 1", "2 print(a)"]);
        let both = [at(first, "old runs"), at(second, "old runs")];
        assert_eq!(desk.shown().unwrap(), both);
        desk.hear(Told::Started(1));
        assert_eq!(desk.shown(), None);
        desk.done(1, End::Finished);
        desk.hear(Told::Started(2));
        desk.print(2, "1\n");
        assert_eq!(desk.shown().unwrap(), [at(first, ""), at(second, "runs 1")]);
        desk.print(2, "1\n2\n");
        desk.done(2, End::Finished);
        assert_eq!(desk.shown().unwrap(), [at(first, ""), at(second, "1|2")]);
        assert_eq!(desk.shown(), None);
    }

    #[test]
    fn a_place_without_a_cell_starts_nothing() {
        let mut desk = Try::new();
        assert_eq!(desk.run(0), Err(Problem::NoCell));
        assert!(desk.log().is_empty() && desk.shown().is_none());
    }

    #[test]
    fn the_last_result_stays_pale_until_the_new_one_comes() {
        let mut desk = Try::new();
        let [first, _] = PLACES;
        desk.run(first).unwrap();
        desk.print(1, "1\n");
        desk.done(1, End::Finished);
        assert_eq!(desk.shown().unwrap(), [at(first, "1")]);
        desk.run(first).unwrap();
        assert_eq!(desk.shown().unwrap(), [at(first, "old runs 1")]);
        // This time the cell prints nothing.
        desk.done(2, End::Finished);
        assert_eq!(desk.shown().unwrap(), [at(first, "")]);
    }

    #[test]
    fn an_edit_makes_results_old_and_moves_them() {
        let mut desk = Try::new();
        let [first, second] = PLACES;
        for (run, place) in [(1, first), (2, second)] {
            desk.run(place).unwrap();
            desk.print(run, "x\n");
            desk.done(run, End::Finished);
        }
        assert_eq!(desk.shown().unwrap(), [at(first, "x"), at(second, "x")]);
        // The window moves the results by itself.
        desk.write(0, "Oh. ");
        assert_eq!(desk.shown(), None);
        desk.write(first + 3, "0");
        let old = [at(first + 5, "old x"), at(second + 5, "old x")];
        assert_eq!(desk.shown().unwrap(), old);
        desk.log();
        desk.run(first).unwrap();
        assert_eq!(desk.log(), ["3 a = 10"]);
    }

    #[test]
    fn cells_after_an_error_did_not_run() {
        let mut desk = Try::new();
        let [first, second] = PLACES;
        desk.run(first).unwrap();
        desk.run(second).unwrap();
        desk.print(1, "E\n");
        desk.done(1, End::Failed);
        desk.done(2, End::Skipped);
        // The error is not old, since the cell would give it again.
        let results = desk.shown().unwrap();
        assert_eq!(results[0], at(first, "E"));
        assert_eq!(results[1], at(second, "old This cell did not run"));
        assert!(desk.desk.work(Job::Stop));
        assert_eq!(desk.log().last().unwrap(), "interrupt");
    }

    #[test]
    fn a_new_kernel_starts_after_the_end_of_the_old_one() {
        let mut desk = Try::new();
        let [first, second] = PLACES;
        desk.run(first).unwrap();
        desk.print(1, "x\n");
        desk.run(second).unwrap();
        desk.done(1, End::Lost);
        desk.hear(Told::Stopped(Stop::Ended("Way\nKilled\n\n".into())));
        assert_eq!(desk.notices(), ["The kernel ended: Killed"]);
        let ended =
            [at(first, "old x|The kernel ended here"), at(second, "old This cell did not run")];
        assert_eq!(desk.shown().unwrap(), ended);
        desk.run(first).unwrap();
        assert_eq!(desk.log(), ["start", "1 a = 1", "2 print(a)", "start", "3 a = 1"]);
        assert!(!desk.desk.work(Job::Close));
        desk.desk.end();
        assert_eq!(desk.log.lock().unwrap().last().unwrap(), "close");
        let Event::Results { results, .. } = desk.events.try_iter().last().unwrap() else {
            panic!()
        };
        assert_eq!(results, []);
    }

    #[test]
    fn a_python_without_a_kernel_says_what_is_missing() {
        let mut desk = Try::new();
        desk.run(PLACES[0]).unwrap();
        desk.hear(Told::Stopped(Stop::NoKernel));
        let [notice] = &desk.notices()[..] else { panic!() };
        assert!(notice.starts_with("python3 has no ipykernel"), "{notice}");
        assert_eq!(desk.shown().unwrap(), [at(PLACES[0], "old This cell did not run")]);
    }
}
