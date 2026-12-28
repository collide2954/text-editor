use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};
use text_editor_interface::{Line, Tone, skeleton};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::*;
use crate::kernel::{Fault, Form, Output, Picture, Plot, PlotKind, Shown};
use crate::sheets::Sheet;

const DOCUMENT: &str = "Hi\n```{python}\na = 1\n```\n\n```{python}\nprint(a)\n```\n";
/// The positions of the last lines of the two cells.
const PLACES: [u32; 2] = [21, 47];

/// A runner that only records its calls.
struct Fake(Rc<RefCell<Vec<String>>>);

impl Runner for Fake {
    fn run(&self, number: u64, code: &str) {
        self.0.borrow_mut().push(format!("{number} {}", code.trim()));
    }

    fn ask(&self, number: u64, expression: &str) {
        let (_, call) = expression.split_once("__import__('json').loads(").unwrap();
        let function = expression.split("__import__('builtins').globals(), '").nth(1).unwrap();
        let (function, _) = function.split_once('\'').unwrap();
        let (arguments, _) = call.split_once("))").unwrap();
        self.0.borrow_mut().push(format!("{number} ask {function} {arguments}"));
    }

    fn interrupt(&self) {
        self.0.borrow_mut().push("interrupt".into());
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.0.borrow_mut().push("close".into());
    }
}

struct Try {
    desk: Desk,
    log: Rc<RefCell<Vec<String>>>,
    messages: UnboundedReceiver<FromPlugin>,
}

impl Try {
    fn new() -> Self {
        Self::with(Format::Quarto, DOCUMENT)
    }

    fn with(format: Format, text: &str) -> Self {
        let (editor, messages) = unbounded_channel();
        let log = Rc::<RefCell<Vec<String>>>::default();
        let own = Rc::clone(&log);
        let start: Start = Box::new(move |_, folder| {
            own.borrow_mut().push(format!("start in {folder}"));
            Box::new(Fake(Rc::clone(&own)))
        });
        Self { desk: Desk::new(format, "/a/b".into(), text.into(), start, editor), log, messages }
    }

    fn run(&mut self, position: u32) {
        let cell = self.desk.at(position).unwrap();
        self.desk.run(cell);
    }

    fn hear(&mut self, told: Told) -> Option<Arrival> {
        self.desk.hear(self.desk.kernels, told)
    }

    fn print(&mut self, run: u64, text: &str) {
        let output = Output::Text { text: text.into(), is_error: false, lost: 0 };
        self.hear(Told::Outputs(run, vec![output]));
    }

    fn done(&mut self, run: u64, end: End) {
        self.hear(Told::Done { run, end, time: Duration::ZERO });
    }

    /// Ends a run that prints a text.
    fn finish(&mut self, run: u64, text: &str) {
        self.print(run, text);
        self.done(run, End::Finished);
    }

    fn write(&mut self, position: usize, text: &str) {
        let mut all = self.desk.text().to_owned();
        all.insert_str(position, text);
        self.desk.set_text(all);
    }

    /// Returns the positions, the states and the lines of the results.
    fn shown(&mut self) -> Vec<(u32, String)> {
        let state = |result: CellResult<'_>| {
            let old = if result.is_old { "old " } else { "" };
            let runs = if result.runs { "runs " } else { "" };
            let text = text(&result.contents.parts);
            (result.position, format!("{old}{runs}{text}").trim().to_owned())
        };
        self.desk.results().into_iter().map(state).collect()
    }

    /// Returns the inputs of the console with their output.
    fn entries(&self) -> Vec<String> {
        let entry = |entry: Entry<'_>| {
            let text = entry.contents.map_or_default(|contents| text(&contents.parts));
            format!("{} {}: {text}", entry.number, entry.code)
        };
        self.desk.entries().map(entry).collect()
    }

    fn answer(&mut self, run: u64, answer: Value) -> Option<Arrival> {
        self.hear(Told::Answered(run, Ok(answer)))
    }

    fn log(&self) -> Vec<String> {
        self.log.take()
    }

    /// Returns the pages for the browser.
    fn pages(&mut self) -> Vec<String> {
        let mut pages = Vec::new();
        while let Ok(message) = self.messages.try_recv() {
            let FromPlugin::OpenPage { format: PageFormat::Html, content } = message else {
                panic!("{message:?}")
            };
            pages.push(String::from_utf8(content).unwrap());
        }
        pages
    }

    fn said(&mut self) -> Vec<String> {
        let mut said = Vec::new();
        while let Ok(message) = self.messages.try_recv() {
            let FromPlugin::Say(text) = message else { panic!("{message:?}") };
            said.push(text);
        }
        said
    }
}

fn text(parts: &[Part]) -> String {
    let text = |part: &Part| match part {
        Part::Line { text, .. } => text.clone(),
        Part::Table(_) => "table".into(),
        Part::Picture(_) => "picture".into(),
        Part::Page(name, _) => (*name).into(),
    };
    parts.iter().map(text).collect::<Vec<_>>().join("|")
}

fn at(place: u32, state: &str) -> (u32, String) {
    (place, state.to_owned())
}

/// Returns an output with a picture of this many bytes.
fn picture(size: usize) -> Output {
    let form = Form::Picture(Picture::new(vec![0; size]));
    Output::Shown(Shown { text: "".into(), form })
}

#[test]
fn the_oldest_results_make_room_for_new_ones() {
    let [first, second] = PLACES;
    let removed = |place| at(place, &format!("{REMOVED}. Run the cell again to see it"));
    let (mut one, mut other) = (Try::new(), Try::new());
    let run = |desk: &mut Try, place, number, size| {
        desk.run(place);
        desk.hear(Told::Outputs(number, vec![picture(size)]));
        desk.done(number, End::Finished);
    };
    run(&mut one, first, 1, 40);
    run(&mut other, first, 1, 41);
    run(&mut one, second, 2, 42);
    let make_room = |one: &mut Try, other: &mut Try, most| {
        limit([&mut one.desk, &mut other.desk].into_iter(), most)
    };
    assert!(!make_room(&mut one, &mut other, 123));
    assert_eq!(one.shown(), [at(first, "picture"), at(second, "picture")]);
    assert!(make_room(&mut one, &mut other, 122));
    assert_eq!(one.shown(), [removed(first), at(second, "picture")]);
    assert_eq!(one.desk.pictures().count(), 1);
    assert_eq!(other.shown(), [at(first, "picture")]);

    // The kernel sends the result of a running cell again, so another one is removed.
    other.run(second);
    other.hear(Told::Outputs(2, vec![picture(90)]));
    assert!(make_room(&mut one, &mut other, 100));
    assert_eq!(one.shown(), [removed(first), removed(second)]);
    assert_eq!(other.shown(), [removed(first), at(second, "runs picture")]);
    assert!(!make_room(&mut one, &mut other, 10));
}

#[test]
fn a_result_goes_when_an_undo_cannot_restore_its_cell() {
    let mut desk = Try::with(Format::Script, "");
    for number in 0..=100 {
        desk.desk.set_text(format!("# %%\n{number}"));
        desk.run(0);
        desk.finish(number + 1, "x");
        desk.desk.set_text(String::new());
        desk.shown();
    }
    assert_eq!(desk.desk.shown.len(), 100);
}

#[test]
fn a_result_is_at_the_last_line_of_its_cell() {
    let mut desk = Try::new();
    let [first, second] = PLACES;
    assert_eq!(desk.shown(), []);
    desk.run(first - 3);
    desk.run(second);
    // The kernel receives one cell at a time.
    assert_eq!(desk.log(), ["start in /a", "1 a = 1"]);
    assert_eq!(desk.shown(), [at(first, "old runs"), at(second, "old runs")]);
    desk.hear(Told::Started(1));
    desk.done(1, End::Finished);
    assert_eq!(desk.log(), ["2 print(a)"]);
    desk.print(2, "1\n");
    assert_eq!(desk.shown(), [at(first, ""), at(second, "runs 1")]);
    desk.finish(2, "1\n2\n");
    assert_eq!(desk.shown(), [at(first, ""), at(second, "1|2")]);
    assert!(!desk.desk.runs());
}

#[test]
fn a_place_without_a_cell_starts_nothing() {
    let mut desk = Try::new();
    assert_eq!(desk.desk.at(0), None);
    assert!(desk.log().is_empty() && desk.shown().is_empty());
    // The empty line at the end of a script belongs to its last cell.
    let mut desk = Try::with(Format::Script, "# %%\na = 1\n");
    desk.run(11);
    assert_eq!(desk.shown(), [at(11, "old runs")]);
}

#[test]
fn a_position_counts_characters() {
    let text = "h\u{e9}\u{1f980}\n# %%\n1\n# %%\n2\n";
    let mut desk = Try::with(Format::Script, text);
    desk.run(9);
    assert_eq!(desk.log(), ["start in /a", "1 1"]);
    desk.run(11);
    assert_eq!(desk.shown(), [at(9, "old runs"), at(18, "old runs")]);
}

#[test]
fn options_can_be_above_a_magic() {
    let mut desk = Try::with(Format::Script, "# %%\n#| label: a\n%%time\na = 1\n");
    desk.run(0);
    assert_eq!(desk.log(), ["start in /a", "1 %%time\n#\n#\na = 1"]);
    // The result belongs to the code in the text.
    desk.finish(1, "x");
    assert_eq!(desk.shown()[0].1, "x");
}

#[test]
fn the_last_result_stays_pale_until_the_new_one_comes() {
    let mut desk = Try::new();
    let [first, _] = PLACES;
    desk.run(first);
    desk.finish(1, "1\n");
    assert_eq!(desk.shown(), [at(first, "1")]);
    desk.run(first);
    assert_eq!(desk.shown(), [at(first, "old runs 1")]);
    // The second run prints nothing.
    desk.done(2, End::Finished);
    assert_eq!(desk.shown(), [at(first, "")]);
}

#[test]
fn an_edit_makes_results_old_and_moves_them() {
    let mut desk = Try::new();
    let [first, second] = PLACES;
    for (run, place) in [(1, first), (2, second)] {
        desk.run(place);
        desk.finish(run, "x\n");
    }
    desk.write(0, "Oh. ");
    assert_eq!(desk.shown(), [at(first + 4, "x"), at(second + 4, "x")]);
    desk.write(24, "0");
    assert_eq!(desk.shown(), [at(first + 5, "old x"), at(second + 5, "old x")]);
    desk.log();
    desk.run(first);
    assert_eq!(desk.log(), ["3 a = 10"]);
}

#[test]
fn cells_after_an_error_did_not_run() {
    let mut desk = Try::new();
    let [first, second] = PLACES;
    desk.run(first);
    desk.run(second);
    desk.print(1, "E\n");
    desk.done(1, End::Failed);
    // The error is not old, because a new run would raise it again.
    assert_eq!(desk.shown(), [at(first, "E"), at(second, "old This cell did not run")]);
    assert_eq!(desk.log(), ["start in /a", "1 a = 1"]);
}

#[test]
fn an_interrupt_clears_the_queue() {
    let mut desk = Try::new();
    let [first, second] = PLACES;
    let idle = Err("No cell is running".to_owned());
    assert_eq!(desk.desk.stop(), idle);
    desk.run(first);
    desk.run(second);
    assert_eq!(desk.desk.stop(), Ok(()));
    assert_eq!(desk.log(), ["start in /a", "1 a = 1", "interrupt"]);
    desk.done(1, End::Failed);
    assert_eq!(desk.log(), Vec::<String>::new());
    assert_eq!(desk.shown()[1], at(second, "old This cell did not run"));
    assert_eq!(desk.desk.stop(), idle);
}

#[test]
fn all_outdated_cells_run_in_order() {
    let mut desk = Try::new();
    let [first, second] = PLACES;
    desk.desk.run_outdated().unwrap();
    desk.finish(1, "");
    desk.finish(2, "1\n");
    assert_eq!(desk.log(), ["start in /a", "1 a = 1", "2 print(a)"]);
    assert_eq!(desk.desk.run_outdated(), Err("Every result is up to date".into()));
    desk.write(45, " ");
    desk.desk.run_outdated().unwrap();
    assert_eq!(desk.log(), ["3 print(a )"]);
    assert_eq!(desk.shown(), [at(first, ""), at(second + 1, "old runs 1")]);
}

#[test]
fn a_new_kernel_starts_after_the_end_of_the_old_one() {
    let mut desk = Try::new();
    let [first, second] = PLACES;
    desk.run(first);
    desk.print(1, "x\n");
    desk.run(second);
    desk.done(1, End::Lost);
    desk.hear(Told::Stopped(Stop::Ended("Killed".into())));
    assert_eq!(desk.said(), ["The kernel ended: Killed"]);
    let ended = [at(first, "old x|The kernel ended here"), at(second, "old This cell did not run")];
    assert_eq!(desk.shown(), ended);
    desk.run(first);
    // The second cell was sent before the message about the end arrived.
    let log = ["start in /a", "1 a = 1", "2 print(a)", "close", "start in /a", "3 a = 1"];
    assert_eq!(desk.log(), log);
}

#[test]
fn another_environment_starts_a_kernel_with_the_next_cell() {
    let mut desk = Try::new();
    let [first, second] = PLACES;
    desk.desk.set_environment(Some("/a/.venv".into()));
    desk.run(first);
    desk.run(second);
    desk.print(1, "x");
    // The values of the user stay until new code runs.
    desk.desk.set_environment(Some("/b".into()));
    assert_eq!(desk.log(), ["start in /a", "1 a = 1"]);
    desk.run(first);
    assert_eq!(desk.log(), ["close", "start in /a", "2 a = 1"]);
    let ended =
        [at(first, "old runs x|The kernel ended here"), at(second, "old This cell did not run")];
    assert_eq!(desk.shown(), ended);
    // The end of the earlier kernel does not change the new one.
    desk.desk.hear(1, Told::Stopped(Stop::Ended("Late".into())));
    desk.finish(2, "y");
    assert_eq!(desk.shown()[0], at(first, "y"));
    assert_eq!(desk.said(), Vec::<String>::new());
    // All results are from an earlier Python.
    desk.desk.set_environment(None);
    desk.desk.run_outdated().unwrap();
    assert_eq!(desk.log(), ["close", "start in /a", "3 a = 1"]);
}

#[test]
fn a_kernel_that_does_not_start_is_explained() {
    for (stop, wanted) in [
        (Stop::Refused("a is not trusted".into()), "a is not trusted"),
        (
            Stop::NoPython,
            "This project does not have an environment with Python. Create one, or select one with \
             M-x select-environment",
        ),
    ] {
        let mut desk = Try::new();
        desk.run(PLACES[0]);
        desk.hear(Told::Stopped(stop));
        let said = desk.said();
        assert!(said.len() == 1 && said[0].starts_with(wanted), "{said:?}");
        assert_eq!(desk.shown(), [at(PLACES[0], "old This cell did not run")]);
    }
}

#[test]
fn a_note_is_quiet() {
    let mut desk = Try::new();
    desk.run(PLACES[0]);
    desk.done(1, End::Skipped);
    let results = desk.desk.results();
    let wanted = Part::Line { text: SKIPPED.into(), tone: Tone::Quiet };
    assert_eq!(results[0].contents.parts, [wanted]);
}

#[test]
fn the_console_shares_the_kernel_with_the_cells() {
    let mut desk = Try::new();
    let [first, second] = PLACES;
    desk.desk.run_outdated().unwrap();
    desk.finish(1, "");
    desk.finish(2, "1\n");
    desk.log();
    desk.desk.evaluate("a = 5".into());
    desk.desk.evaluate("a".into());
    assert_eq!(desk.log(), ["3 a = 5"]);
    assert_eq!(desk.entries(), ["1 a = 5: ", "2 a: "]);
    // The next input does not depend on the one with an error.
    let fault = Fault { name: "NameError".into(), value: "b".into(), trace: "".into() };
    desk.hear(Told::Outputs(3, vec![Output::Fault(fault)]));
    desk.done(3, End::Failed);
    assert_eq!(desk.log(), ["4 a"]);
    desk.finish(4, "5\n");
    assert_eq!(desk.entries(), ["1 a = 5: NameError: b", "2 a: 5"]);
    // The results stay, because a render has the same ones.
    assert_eq!(desk.shown(), [at(first, ""), at(second, "1")]);
}

#[test]
fn the_console_keeps_its_last_inputs() {
    let mut desk = Try::new();
    for number in 1..=102 {
        desk.desk.evaluate(number.to_string());
        desk.finish(number, "x");
    }
    desk.desk.evaluate("a".into());
    desk.desk.evaluate("b".into());
    desk.desk.stop().unwrap();
    desk.done(103, End::Failed);
    let entries = desk.entries();
    assert_eq!((entries.len(), &*entries[0]), (100, "5 5: x"));
    assert_eq!(entries[98..], ["103 a: ", "104 b: This code did not run"]);
    assert_eq!(desk.desk.shown.len(), 100);
}

const ONE: &str = "ask variables \"[]\"";

const TOO_SLOW: &str = "Reading the variables took too long";

/// Returns an answer with one variable.
fn variable(name: &str, is_table: bool) -> Value {
    json!({"ok": {"variables": [[name, "int", "", "1", is_table]], "others": 0}})
}

const INTERRUPT: &str = "KeyboardInterrupt: ";

#[test]
fn variables_are_read_after_the_last_run() {
    let mut desk = Try::new();
    let [first, second] = PLACES;
    desk.desk.watch(true);
    assert_eq!(desk.log(), Vec::<String>::new());
    desk.run(first);
    desk.run(second);
    desk.done(1, End::Finished);
    desk.done(2, End::Finished);
    assert_eq!(desk.log(), ["start in /a", "1 a = 1", "2 print(a)", &format!("3 {ONE}")]);
    desk.answer(3, variable("a", false));
    let one = Variable {
        name: "a".into(),
        kind: "int".into(),
        size: String::new(),
        value: "1".into(),
        is_table: false,
    };
    assert_eq!(desk.desk.variables(), [one]);
    desk.desk.watch(true);
    assert_eq!(desk.log(), Vec::<String>::new());
    desk.desk.watch(false);
    desk.run(first);
    desk.done(4, End::Finished);
    assert_eq!(desk.log(), ["4 a = 1"]);
    desk.desk.watch(true);
    assert_eq!(desk.log(), [format!("5 {ONE}")]);
    desk.hear(Told::Stopped(Stop::Closed));
    assert_eq!(desk.desk.variables(), []);
}

/// Returns a desk whose kernel reads the variables after the first cell.
fn reading() -> Try {
    let mut desk = Try::new();
    desk.desk.watch(true);
    desk.run(PLACES[0]);
    desk.done(1, End::Finished);
    assert_eq!(desk.log(), ["start in /a", "1 a = 1", &format!("2 {ONE}")]);
    desk
}

#[test]
fn slow_variables_can_be_interrupted() {
    let mut desk = reading();
    assert!(!desk.desk.runs());
    desk.run(PLACES[1]);
    desk.desk.stop().unwrap();
    assert_eq!(desk.log(), ["interrupt"]);
    assert_eq!(desk.shown()[1], at(PLACES[1], "old This cell did not run"));
}

#[test]
fn slow_variables_stay_unknown_until_the_next_run() {
    let mut desk = reading();
    let limit = desk.desk.limit().unwrap();
    desk.run(PLACES[1]);
    desk.desk.check_limit(limit - Duration::from_millis(1));
    assert_eq!(desk.log(), Vec::<String>::new());
    for _ in 0..2 {
        desk.desk.check_limit(limit);
    }
    assert_eq!((desk.log(), desk.said()), (vec!["interrupt".into()], vec![TOO_SLOW.into()]));
    desk.hear(Told::Answered(2, Err(INTERRUPT.into())));
    // The cell still runs, and the variables are read again after it.
    assert_eq!(desk.log(), ["3 print(a)"]);
    desk.done(3, End::Finished);
    assert_eq!(desk.log(), [format!("4 {ONE}")]);
    desk.hear(Told::Answered(4, Err(INTERRUPT.into())));
    assert_eq!((desk.log(), desk.desk.limit()), (vec![], None));
}

#[test]
fn bars_stand_for_the_variables_until_the_kernel_sends_them() {
    let lines = |desk: &mut Try| Sheet::Variables.lines(&mut desk.desk, 80, |_, _, _| None).lines;
    let cells = |line: &Line| line.pieces.iter().map(|piece| piece.cell).collect::<Vec<_>>();
    let mut desk = Try::new();
    desk.desk.watch(true);
    assert_eq!(lines(&mut desk)[0].pieces[0].text, "No variables");
    desk.run(PLACES[0]);
    let waiting = lines(&mut desk);
    assert_eq!(waiting.iter().filter(|line| skeleton::is_pending(line)).count(), skeleton::ROWS);
    desk.done(1, End::Finished);
    assert_eq!(lines(&mut desk), waiting);
    desk.answer(2, json!({"ok": {"variables": [["a", "int", "1", "1", false]], "others": 0}}));
    let known = lines(&mut desk);
    assert_eq!(known[0], waiting[0]);
    assert_eq!(cells(&known[1]), cells(&waiting[1]));
    // The list stays while other code runs.
    desk.run(PLACES[1]);
    assert_eq!(lines(&mut desk), known);
    desk.done(3, End::Finished);
    desk.hear(Told::Answered(4, Err(INTERRUPT.into())));
    let unknown = "The variables are unknown until the next run";
    assert_eq!(lines(&mut desk)[0].pieces[0].text, unknown);
}

/// Returns the request for the rows of the table `d` from `first`.
fn ask_for(first: usize) -> String {
    format!(r#"ask table "[\"d\",{first},1000,48,2097152]""#)
}

fn rows(count: usize) -> Value {
    let rows = vec![["1"]; count];
    json!({"ok": {"heads": [["a"]], "rows": rows, "labels": 0, "count": 7, "note": ""}})
}

#[test]
fn a_table_arrives_after_the_runs() {
    let mut desk = Try::new();
    let idle = Err("The kernel is not running".to_owned());
    assert_eq!(desk.desk.load("d".into(), 0), idle);
    desk.run(PLACES[0]);
    desk.desk.load("d".into(), 0).unwrap();
    desk.done(1, End::Finished);
    assert_eq!(desk.log(), ["start in /a", "1 a = 1", &format!("2 {}", ask_for(0))]);
    assert_eq!(desk.answer(2, rows(3)), Some(Arrival::Table));
    let loaded = |desk: &Try| desk.desk.table().map(|own| (own.table.rows.len(), own.count));
    assert_eq!(loaded(&desk), Some((3, 7)));
    // The next rows do not open the view again.
    desk.desk.load("d".into(), 3).unwrap();
    assert_eq!(desk.answer(3, rows(2)), None);
    assert_eq!(loaded(&desk), Some((5, 7)));
    desk.desk.load("d".into(), 3).unwrap();
    assert_eq!(desk.answer(4, rows(2)), None);
    assert_eq!(loaded(&desk), Some((5, 7)));
    assert_eq!(desk.answer(5, json!({"error": "late"})), None);
    desk.desk.load("e".into(), 0).unwrap();
    assert_eq!(desk.answer(5, json!({"error": "KeyError: 'e'"})), None);
    assert_eq!(desk.said(), ["KeyError: 'e'"]);
}

#[test]
fn a_run_loads_the_open_table_again() {
    let mut desk = reading();
    desk.answer(2, variable("d", true));
    desk.desk.load("d".into(), 0).unwrap();
    assert_eq!(desk.answer(3, rows(3)), Some(Arrival::Table));
    desk.log();
    desk.run(PLACES[0]);
    desk.done(4, End::Finished);
    desk.answer(5, variable("d", true));
    assert_eq!(desk.log()[2], format!("6 {}", ask_for(0)));
    assert_eq!(desk.answer(6, rows(1)), None);
    assert_eq!(desk.desk.table().map(|own| own.table.rows.len()), Some(1));
    // The code can delete the variable.
    desk.run(PLACES[0]);
    desk.done(7, End::Finished);
    desk.answer(8, variable("e", false));
    desk.answer(9, json!({"error": "KeyError: 'd'"}));
    assert_eq!((desk.desk.table(), desk.log().len()), (None, 3));
    assert_eq!(desk.said(), Vec::<String>::new());
}

/// Returns a desk whose kernel loads the open table `d` again after a run.
fn loading_again() -> Try {
    let mut desk = reading();
    desk.answer(2, variable("d", true));
    desk.desk.load("d".into(), 0).unwrap();
    desk.answer(3, rows(3));
    desk.run(PLACES[0]);
    desk.done(4, End::Finished);
    desk.answer(5, variable("d", true));
    assert_eq!(desk.log().last(), Some(&format!("6 {}", ask_for(0))));
    desk
}

#[test]
fn an_open_table_that_is_slow_does_not_keep_the_next_cells() {
    let mut desk = loading_again();
    assert!(!desk.desk.runs());
    let limit = desk.desk.limit().unwrap();
    desk.run(PLACES[1]);
    desk.desk.check_limit(limit);
    assert_eq!(desk.said(), ["Reading the table took too long"]);
    desk.hear(Told::Answered(6, Err(INTERRUPT.into())));
    assert_eq!(desk.log(), ["interrupt", "7 print(a)"]);
    let table = |desk: &Try| desk.desk.table().map(|own| (own.table.rows.len(), own.is_old));
    assert_eq!(table(&desk), Some((3, true)));
    // The later runs do not read it again before the user wants it.
    desk.done(7, End::Finished);
    desk.answer(8, variable("d", true));
    assert_eq!(desk.log(), [format!("8 {ONE}")]);
    assert_eq!(desk.desk.table().map(Loaded::next), Some(0));
    desk.desk.load("d".into(), 0).unwrap();
    assert_eq!((desk.log(), desk.desk.limit()), (vec![format!("9 {}", ask_for(0))], None));
    assert_eq!(desk.answer(9, rows(2)), Some(Arrival::Table));
    assert_eq!(table(&desk), Some((2, false)));
}

#[test]
fn the_user_can_interrupt_a_slow_table() {
    let mut desk = reading();
    desk.answer(2, variable("d", true));
    desk.log();
    desk.desk.load("d".into(), 0).unwrap();
    assert!(desk.desk.runs());
    desk.desk.load("e".into(), 0).unwrap();
    desk.desk.stop().unwrap();
    assert_eq!(desk.log(), [&format!("3 {}", ask_for(0)), "interrupt"]);
    assert_eq!(desk.hear(Told::Answered(3, Err(INTERRUPT.into()))), None);
    assert_eq!((desk.said(), desk.desk.table()), (vec!["Reading d was interrupted".into()], None));
    assert_eq!(desk.desk.stop(), Err("No cell is running".into()));

    let mut desk = loading_again();
    desk.desk.stop().unwrap();
    desk.hear(Told::Answered(6, Err(INTERRUPT.into())));
    assert_eq!((desk.said(), desk.desk.table().map(|own| own.is_old)), (vec![], Some(true)));
}

#[test]
fn a_run_in_the_queue_reads_the_open_table_later() {
    let mut desk = loading_again();
    desk.answer(6, rows(3));
    desk.run(PLACES[0]);
    desk.done(7, End::Finished);
    desk.run(PLACES[1]);
    desk.log();
    desk.answer(8, variable("d", true));
    assert_eq!(desk.log(), ["9 print(a)"]);
    desk.done(9, End::Finished);
    desk.answer(10, variable("d", true));
    assert_eq!(desk.log(), [format!("10 {ONE}"), format!("11 {}", ask_for(0))]);
}

#[test]
fn a_table_has_a_maximum_size() {
    let mut desk = Try::new();
    desk.run(PLACES[0]);
    desk.done(1, End::Finished);
    let large =
        json!({"ok": {"heads": [], "rows": [["x".repeat(5 << 20)]], "labels": 0, "count": 9}});
    desk.desk.load("d".into(), 0).unwrap();
    desk.answer(2, large.clone());
    let is_full = |desk: &Try| desk.desk.table().unwrap().is_full();
    assert!(!is_full(&desk));
    desk.desk.load("d".into(), 1).unwrap();
    desk.answer(3, large);
    assert!(is_full(&desk));
    let lines = Sheet::Table.lines(&mut desk.desk, 80, |_, _, _| None).lines;
    let last = lines.last().unwrap();
    let text = "The first 2 of 9 rows. The table is too large to load more";
    assert_eq!((&*last.pieces[0].text, last.item), (text, None));
}

#[test]
fn a_kernel_starts_again_at_the_word_of_the_user() {
    let mut desk = Try::new();
    let [first, second] = PLACES;
    assert_eq!(desk.desk.restart(), Err("The kernel is not running".into()));
    desk.run(first);
    desk.finish(1, "x");
    desk.run(second);
    desk.desk.restart().unwrap();
    assert_eq!(desk.log(), ["start in /a", "1 a = 1", "2 print(a)", "close"]);
    assert_eq!(desk.shown(), [at(first, "old x"), at(second, "old The kernel ended here")]);
    desk.run(first);
    assert_eq!(desk.log(), ["start in /a", "3 a = 1"]);
}

#[test]
fn a_fold_stays_after_another_run() {
    let mut desk = Try::new();
    let cell = desk.desk.at(PLACES[1]).unwrap();
    let is_folded = |desk: &mut Try| desk.desk.results()[0].is_folded;
    assert_eq!(desk.desk.fold(cell), Err(NOT_FOLDED.into()));
    desk.run(PLACES[1]);
    assert_eq!(desk.desk.fold(cell), Err(NOT_FOLDED.into()));
    desk.finish(1, "x");
    desk.desk.fold(cell).unwrap();
    assert!(is_folded(&mut desk));
    desk.run(PLACES[1]);
    desk.finish(2, "y");
    assert!(is_folded(&mut desk));
    desk.desk.fold(cell).unwrap();
    assert!(!is_folded(&mut desk));
}

/// The position of the parameter in the first cell.
const PARAMETER: u32 = 15;

/// Returns the values of the last comparison, whether some of its code waits, and the results of each
/// cell.
fn comparison(desk: &mut Try) -> Option<(Vec<String>, bool, Vec<Vec<String>>)> {
    let Comparison { values, runs, cells, .. } = desk.desk.comparison()?;
    let result = |own: Option<&Contents>| own.map_or_default(|contents| text(&contents.parts));
    let cells = cells.iter().map(|cell| cell.results.iter().copied().map(result).collect());
    Some((values.to_vec(), runs, cells.collect()))
}

fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

#[test]
fn a_comparison_runs_the_dependent_cells_for_each_value() {
    let mut desk = Try::new();
    assert_eq!(desk.desk.parameter(PARAMETER), Ok(("a".into(), "1".into())));
    assert!(desk.desk.parameter(PLACES[1]).is_err());
    for values in ["1", "+", ""] {
        assert!(desk.desk.compare(PARAMETER, values).is_err(), "{values}");
    }
    assert_eq!((desk.log(), comparison(&mut desk)), (vec![], None));

    desk.desk.compare(PARAMETER, "2, 3").unwrap();
    desk.finish(1, "");
    let values = words(&["1", "2", "3"]);
    let cells = |results: [&str; 3]| vec![words(&results)];
    assert_eq!(comparison(&mut desk), Some((values.clone(), true, vec![])));
    desk.finish(2, "1\n");
    desk.finish(3, "");
    assert_eq!(desk.log()[1..], ["1 a = 1", "2 print(a)", "3 a = 2", "4 print(a)"]);
    assert_eq!(comparison(&mut desk), Some((values.clone(), true, cells(["1", "", ""]))));
    // An error only ends the runs for its own value.
    desk.print(4, "2\n");
    desk.done(4, End::Failed);
    desk.finish(5, "");
    desk.finish(6, "3\n");
    assert_eq!(comparison(&mut desk), Some((values.clone(), false, cells(["1", "2", "3"]))));
    // The kernel then has the values of the text again.
    desk.finish(7, "");
    desk.finish(8, "other\n");
    assert_eq!(desk.log(), ["5 a = 3", "6 print(a)", "7 a = 1", "8 print(a)"]);
    assert_eq!(desk.shown()[1], at(PLACES[1], "other"));
    assert_eq!(comparison(&mut desk), Some((values, false, cells(["1", "2", "3"]))));
    assert!(desk.desk.run_outdated().is_err());
}

#[test]
fn each_trial_starts_with_a_new_value() {
    let text = "# %%\nt = []\n# %%\na = 1\n# %%\nt.append(a)\nt\n";
    let mut desk = Try::with(Format::Script, text);
    let position = text.find("a = 1").unwrap().try_into().unwrap();
    desk.desk.compare(position, "2").unwrap();
    for (run, result) in (1..).zip(["", "", "[1]", "", "", "[2]", "", "", "[1]"]) {
        desk.finish(run, result);
    }
    let codes = |a| ["t = []".to_owned(), format!("a = {a}"), "t.append(a)\nt".into()];
    let codes = [1, 2, 1].into_iter().flat_map(codes);
    let runs: Vec<_> = (1..).zip(codes).map(|(run, code)| format!("{run} {code}")).collect();
    assert_eq!(desk.log()[1..], runs);
    // The list itself does not depend on the parameter.
    let results = vec![words(&["[1]", "[2]"])];
    assert_eq!(comparison(&mut desk), Some((words(&["1", "2"]), false, results)));
    assert!(desk.desk.run_outdated().is_err());
}

#[test]
fn an_interrupted_comparison_leaves_old_results() {
    let mut desk = Try::new();
    desk.desk.compare(PARAMETER, "2").unwrap();
    desk.finish(1, "");
    desk.finish(2, "1\n");
    desk.finish(3, "");
    desk.desk.stop().unwrap();
    desk.done(4, End::Failed);
    desk.log();
    assert_eq!(desk.shown()[1], at(PLACES[1], "old 1"));
    assert_eq!(comparison(&mut desk).unwrap().2, [words(&["1", ""])]);
    desk.desk.run_outdated().unwrap();
    desk.finish(5, "");
    assert_eq!(desk.log(), ["5 a = 1", "6 print(a)"]);
}

#[test]
fn a_new_comparison_replaces_the_last_one() {
    let mut desk = Try::new();
    desk.desk.compare(PARAMETER, "2, 3").unwrap();
    desk.finish(1, "");
    desk.finish(2, "1\n");
    desk.finish(3, "");
    desk.desk.compare(PARAMETER, "4").unwrap();
    // The running code is from the last one.
    desk.finish(4, "2\n");
    assert_eq!(comparison(&mut desk), Some((words(&["1", "4"]), true, vec![])));
    let mut run = 5;
    while desk.desk.runs() {
        let is_print = desk.log.borrow().last().unwrap().contains("print");
        desk.finish(run, if is_print { "new" } else { "" });
        run += 1;
    }
    assert_eq!(comparison(&mut desk).unwrap().2, [words(&["new", "new"])]);
    assert!(desk.desk.shown.keys().all(|own| !desk.desk.is_past(*own)));
    assert!(desk.desk.run_outdated().is_err());
}

#[test]
fn the_results_of_a_comparison_count_as_results() {
    let mut desk = Try::new();
    desk.desk.compare(PARAMETER, "2").unwrap();
    desk.finish(1, "");
    for run in [2, 4, 6] {
        desk.hear(Told::Outputs(run, vec![picture(100)]));
        desk.done(run, End::Finished);
        desk.finish(run + 1, "");
    }
    assert_eq!(desk.desk.pictures().count(), 3);
    assert!(limit([&mut desk.desk].into_iter(), 200));
    let results = comparison(&mut desk).unwrap().2;
    assert_eq!(results, [words(&[REMOVED, "picture"])]);
}

#[test]
fn the_pages_of_a_result_open_in_the_browser() {
    let mut desk = Try::new();
    let shown = |form| Output::Shown(Shown { text: "".into(), form });
    let first = desk.desk.at(PLACES[0]).unwrap();
    assert!(!desk.desk.browse(Source::Cell(first)));
    desk.run(PLACES[0]);
    let plot = Form::Plot(Plot { kind: PlotKind::Plotly, data: "{}".into() });
    desk.hear(Told::Outputs(1, vec![shown(Form::Page("<p>\u{e9}</p>".into())), shown(plot)]));
    desk.done(1, End::Finished);
    desk.log();
    desk.desk.browse(Source::Cell(first));
    assert_eq!(desk.log(), [r#"2 ask plot "[\"plotly\",\"{}\"]""#]);
    assert!(desk.desk.runs());
    let [page] = &desk.pages()[..] else { panic!() };
    assert!(page.contains("utf-8") && page.contains("<p>\u{e9}</p>"));
    desk.answer(2, json!({"ok": "<html>"}));
    assert_eq!(desk.pages(), ["<html>"]);
    assert!(!desk.desk.runs());

    desk.desk.browse(Source::Cell(first));
    desk.pages();
    desk.desk.stop().unwrap();
    desk.hear(Told::Answered(3, Err("KeyboardInterrupt: ".into())));
    desk.desk.evaluate("b".into());
    let large = "a".repeat(LARGEST_PAGE);
    desk.hear(Told::Outputs(4, vec![shown(Form::Page(large.into()))]));
    desk.desk.browse(Source::Console(1));
    assert_eq!(
        desk.said(),
        ["The page was interrupted", "The browser gets pages of up to 16 MiB, and this has 17 MiB"]
    );
}
