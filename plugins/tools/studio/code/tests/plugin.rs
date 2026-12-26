//! Tests of the whole plugin, from the commands of the user to a made-up kernel.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, fs};

use shared::made_up;
use shared::programs::Programs;
use text_editor_interface::{
    Answer, Block, BlockId, Button, Call, Document, DocumentEvent, DocumentId, DocumentPlace, Form,
    FromPlugin, Line, Place, Program, Project, QuestionId, TextEdit, ToPlugin, View, ViewId, path,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::{JoinHandle, LocalSet, spawn_local};
use tokio::time::timeout;

const PATH: &str = "/work/notes/a.qmd";
const ID: DocumentId = DocumentId(7);
const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };
/// Is in the place of Quarto. The text on the disk has the outputs of the cells after `print`.
const QUARTO: &str = r#"
import json, os, sys, time

words = sys.argv[1:]
text = open(words[1]).read()
if "keep-ipynb:true" in words:
    cells = [part.split("\n```")[0] for part in text.split("print ")[1:]]
    outputs = [[{"output_type": "stream", "name": "stdout", "text": [cell + "\n"]}] for cell in cells]
    cells = [{"cell_type": "code", "outputs": output} for output in outputs]
    with open("a.quarto_ipynb", "w") as file:
        json.dump({"cells": cells}, file)
print(*words, os.environ["NO_COLOR"], os.path.isabs(os.environ["QUARTO_PYTHON"]), flush=True)
if "forever" in text:
    time.sleep(1000)
if "bad" in text:
    sys.exit("\033[31mERROR\033[39m: bad")
with open("a.html", "w") as file:
    file.write("<img src='a.png'>" if "picture" in text else "<img src='data:image/png;base64,AA'>")
print("Output created: a.html", file=sys.stderr)
"#;
/// Is in the place of uv. The lock file has its behavior.
const UV: &str = r#"
import sys, time

print(*sys.argv[1:], flush=True)
behavior = open("uv.lock").read()
if behavior == "forever":
    time.sleep(1000)
sys.exit("error: " + behavior if behavior else 0)
"#;
/// Is long enough for a computer that does much else.
const PATIENCE: Duration = Duration::from_secs(60);

#[test]
#[ignore = "this is the kernel of the other tests"]
fn plays_a_kernel() {
    made_up::play();
}

/// What the window shows of the plugin.
#[derive(Debug, Default)]
struct Shown {
    blocks: Vec<Block>,
    buttons: Vec<Button>,
    status: [String; 2],
    revealed: Option<BlockId>,
    said: Vec<String>,
    views: Vec<View>,
    /// The view in the pane, and whether the cursor is in it.
    pane: Option<(ViewId, bool)>,
    /// The line that each view was last scrolled to.
    points: HashMap<ViewId, u32>,
    /// The position to which the cursor in the file has moved.
    went: Option<u32>,
    question: Option<(QuestionId, Vec<String>)>,
    /// The label of the last question for a text.
    label: String,
    /// The pages for the browser.
    pages: Vec<String>,
    /// The reason to ask before the window closes.
    unfinished: Option<String>,
}

impl Shown {
    fn receive(&mut self, message: FromPlugin) {
        match message {
            FromPlugin::Blocks { document: ID, blocks, .. } => self.replace(blocks),
            FromPlugin::Buttons { document: ID, buttons, .. } => self.buttons = buttons,
            FromPlugin::DocumentStatus { document: ID, state, note } => self.status = [state, note],
            FromPlugin::Reveal { document: ID, block } => self.revealed = Some(block),
            FromPlugin::Say(text) => self.said.push(text),
            FromPlugin::OpenBelow(view) => {
                self.views.retain(|own| own.id != view.id);
                self.views.push(view);
            }
            FromPlugin::Change { view, first, end, lines } => {
                let own = self.views.iter_mut().find(|own| own.id == view).unwrap();
                own.lines.splice(first as usize..end as usize, lines);
            }
            FromPlugin::Point { view, line, .. } => drop(self.points.insert(view, line)),
            FromPlugin::Show { view } => self.pane = Some((view, true)),
            FromPlugin::Peek { view } => self.pane = Some((view, false)),
            FromPlugin::Close { view } => self.views.retain(|own| own.id != view),
            FromPlugin::GoIn { document: ID, position, .. } => self.went = Some(position),
            FromPlugin::Ask { question, form: Form::Recall { earlier }, .. } => {
                self.question = Some((question, earlier));
            }
            FromPlugin::Ask { question, label, form: Form::Text { .. } | Form::Confirmation } => {
                (self.question, self.label) = (Some((question, Vec::new())), label);
            }
            FromPlugin::Unfinished(reason) => self.unfinished = reason,
            FromPlugin::OpenPage { content, .. } => {
                self.pages.push(String::from_utf8(content).unwrap());
            }
            message => panic!("{message:?}"),
        }
    }

    /// Returns the lines of a view.
    fn view(&self, name: &str) -> Vec<String> {
        let view = self.views.iter().find(|view| view.name == name);
        view.into_iter().flat_map(|view| &view.lines).map(text).collect()
    }

    /// Returns the name of the view in the pane, and whether the cursor is in it.
    fn pane(&self) -> Option<(&str, bool)> {
        let (id, is_read) = self.pane?;
        let view = self.views.iter().find(|view| view.id == id)?;
        Some((&view.name, is_read))
    }

    /// Replaces the blocks. A block without lines keeps those that it had.
    fn replace(&mut self, mut blocks: Vec<Block>) {
        for block in blocks.iter_mut().filter(|block| block.lines.is_none()) {
            let old = self.blocks.iter().find(|old| old.id == block.id);
            block.lines.clone_from(&old.unwrap().lines);
        }
        self.blocks = blocks;
    }

    /// Returns the text of each block, with a sign before the ones that are out of date.
    fn texts(&self) -> Vec<String> {
        let block = |block: &Block| {
            let lines: Vec<_> = block.lines.iter().flatten().map(text).collect();
            format!("{}{}", if block.is_old { "old " } else { "" }, lines.join("|"))
        };
        self.blocks.iter().map(block).collect()
    }
}

/// Returns the pieces of a line, with one space for a gap between them.
fn text(line: &Line) -> String {
    let mut text = String::new();
    for piece in &line.pieces {
        if text.chars().count() < usize::from(piece.cell) {
            text.push(' ');
        }
        text.push_str(&piece.text);
    }
    text
}

/// A window with an open file, and a kernel that this program plays.
struct Window {
    plugin: UnboundedSender<ToPlugin>,
    messages: UnboundedReceiver<FromPlugin>,
    programs: Programs,
    /// The folder of the file.
    folder: String,
    /// The way in which the made-up kernels work.
    kernel: &'static str,
    /// The plugin itself.
    work: JoinHandle<()>,
    shown: Shown,
}

impl Window {
    /// Starts the plugin with a file.
    fn new(path: &str, text: &str) -> Self {
        let (plugin, queue) = unbounded_channel();
        let (editor, messages) = unbounded_channel();
        let work = spawn_local(wasm_plugin_studio::run(queue, editor));
        let programs = Programs::new(plugin.clone());
        let folder = path::parent(path).unwrap().to_owned();
        let (kernel, shown) = ("plain", Shown::default());
        let window = Self { plugin, messages, programs, folder, kernel, work, shown };
        window.tell(ToPlugin::Attached { zone: "America/Chicago".into(), width: 80 });
        let (path, text) = (path.to_owned(), text.to_owned());
        let document = Document { id: ID, path, text, is_saved: true };
        window.tell(ToPlugin::Document(DocumentEvent::Opened(document)));
        window
    }

    fn tell(&self, message: ToPlugin) {
        self.plugin.send(message).unwrap();
    }

    fn command(&self, command: &str, position: u32) {
        let place = DocumentPlace { document: ID, position };
        // The folder of the file is the project.
        let folder = self.folder.clone();
        let project = Project { folder, path: PATH.into(), environment: None };
        self.tell(ToPlugin::RunAt { command: command.into(), place, project: Some(project) });
    }

    /// Runs a command in the line of a view that has this text.
    fn command_in(&self, name: &str, command: &str, line: &str) {
        let view = self.shown.views.iter().find(|view| view.name == name).unwrap();
        let place = view.lines.iter().position(|own| text(own) == line);
        let place = place.unwrap_or_else(|| panic!("{:?}", self.shown.view(name)));
        let (id, item) = (view.id, view.lines[place].item);
        let line = place.try_into().unwrap();
        let place = Place { view: id, line, item, input: None, cursor: None };
        self.tell(ToPlugin::Run { command: command.into(), place: Some(place) });
    }

    /// Answers the open prompt.
    fn answer(&mut self, code: Option<&str>) {
        let (question, _) = self.shown.question.take().unwrap();
        let answer = code.map(|code| Answer::Text(code.into()));
        self.tell(ToPlugin::Answered { question, answer });
    }

    fn insert(&self, position: u32, text: &str) {
        let edits = vec![TextEdit { start: position, end: position, text: text.into() }];
        self.tell(ToPlugin::Document(DocumentEvent::Changed { document: ID, edits }));
    }

    /// Handles messages of the plugin until the window shows what the test waits for.
    async fn until(&mut self, is_there: impl Fn(&Shown) -> bool) {
        while !is_there(&self.shown) {
            let message = timeout(PATIENCE, self.messages.recv()).await;
            let message = message.unwrap_or_else(|_| panic!("{:?}", self.shown)).unwrap();
            self.handle(message).await;
        }
    }

    /// Handles messages of the plugin until a file is there, or until it is gone.
    async fn until_file(&mut self, file: &Path, is_there: bool) {
        let start = Instant::now();
        while file.exists() != is_there {
            assert!(start.elapsed() < PATIENCE, "{:?}", self.shown);
            let message = timeout(Duration::from_millis(10), self.messages.recv()).await;
            if let Ok(Some(message)) = message {
                self.handle(message).await;
            }
        }
    }

    async fn handle(&mut self, mut message: FromPlugin) {
        if let FromPlugin::Call { call: Call::Start { program, .. }, .. } = &mut message {
            assert_eq!(program.folder, self.folder);
            replace(program, self.kernel);
        }
        if let Some(message) = self.programs.receive(message).await {
            self.shown.receive(message);
        }
    }
}

/// Puts a made-up program in the place of a real one. Only the files are handled by a real Python.
fn replace(program: &mut Program, kernel: &str) {
    let script = match &*program.name {
        "quarto" => Some(QUARTO),
        "uv" => Some(UV),
        _ => None,
    };
    if script.is_some() || program.arguments[0] == "-I" {
        program.name = PYTHON.into();
        if let Some(script) = script {
            program.arguments.splice(0..0, ["-c".into(), script.into()]);
        }
        return;
    }
    assert_eq!(program.name, "python");
    program.name = env::current_exe().unwrap().display().to_string();
    let words = ["--ignored", "--exact", "plays_a_kernel", "--nocapture", kernel];
    program.arguments = words.map(str::to_owned).to_vec();
    program.folder = ".".into();
}

fn with(text: &str, check: impl AsyncFnOnce(&mut Window)) {
    with_file(PATH, text, check);
}

/// Runs a test in the runtime of a plugin, which has one thread.
fn with_file(path: &str, text: &str, check: impl AsyncFnOnce(&mut Window)) {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(LocalSet::new().run_until(async {
        let mut window = Window::new(path, text);
        check(&mut window).await;
        let Window { plugin, programs, work, .. } = window;
        // The kernel ends with the programs, and the plugin with its connection.
        drop((plugin, programs));
        timeout(PATIENCE, work).await.unwrap().unwrap();
    }));
}

#[test]
fn a_cell_shows_its_output_below_it() {
    with("Hi\n```{python}\nprint a\tb\nvalue 42\n```\n", async |window| {
        window.command("studio-run", 15);
        window.until(|shown| shown.status[0] == "run").await;
        assert_eq!(window.shown.revealed, Some(BlockId(1)));
        window.until(|shown| shown.status[0].is_empty()).await;
        assert_eq!(window.shown.texts(), ["a   b|42"]);
        assert_eq!(window.shown.blocks[0].position, 34);

        // The window moves the block itself, so the text is the only news.
        window.insert(24, "c");
        window.until(|shown| shown.status[1] == "1 outdated").await;
        assert_eq!(window.shown.texts(), ["old a   b|42"]);
        assert_eq!(window.shown.blocks[0].position, 35);
        window.command("studio-run-outdated", 0);
        window.until(|shown| shown.status == ["", ""]).await;
        assert_eq!(window.shown.texts(), ["a   bc|42"]);
    });
}

#[test]
fn a_running_cell_can_be_interrupted() {
    with("```{python}\nprint a\nforever\n```\n```{python}\nprint a\n```\n", async |window| {
        window.command("studio-interrupt", 0);
        window.until(|shown| !shown.said.is_empty()).await;
        assert_eq!(window.shown.said, ["No cell is running"]);
        window.command("studio-run-outdated", 0);
        window.until(|shown| shown.texts().first().is_some_and(|text| text == "a")).await;
        window.command("studio-interrupt", 0);
        window.until(|shown| shown.status[0].is_empty()).await;
        let wanted = ["a|KeyboardInterrupt", "old This cell did not run"];
        assert_eq!(window.shown.texts(), wanted);
    });
}

#[test]
fn a_running_and_a_waiting_cell_have_their_own_buttons() {
    let text = "Hi\n```{python}\nforever\n```\n\n```{python}\nprint a\n```\n";
    with(text, async |window| {
        window.command("studio-run", 45);
        window.until(|shown| shown.texts() == ["a"] && shown.status[0].is_empty()).await;
        assert_eq!(window.shown.buttons, []);

        window.command("studio-run", 3);
        window.command("studio-run", 45);
        window.until(|shown| shown.buttons.len() == 2).await;
        let button = |own: &Button| (own.position, own.label.clone(), own.command.clone());
        let stop = |position| (position, "Stop".into(), Some("studio-interrupt".into()));
        let waits = |position| (position, "Waiting".into(), None);
        let buttons: Vec<_> = window.shown.buttons.iter().map(button).collect();
        assert_eq!(buttons, [stop(3), waits(28)]);

        window.insert(0, "Oh\n");
        window.until(|shown| shown.buttons[0].position == 6).await;
        assert_eq!(window.shown.buttons[1].position, 31);
        window.command("studio-interrupt", 0);
        window.until(|shown| shown.buttons.is_empty() && shown.status[0].is_empty()).await;
    });
}

#[test]
fn a_command_without_a_cell_has_a_reason() {
    with("Hi\n", async |window| {
        window.command("studio-run", 0);
        window.command("studio-run-outdated", 0);
        window.until(|shown| shown.said.len() == 2).await;
        assert_eq!(
            window.shown.said,
            ["The cursor is not in a cell", "Every result is up to date"]
        );
    });
}

const SCRIPT: &str = "/work/notes/a.py";

#[test]
fn the_results_of_a_script_are_in_their_own_view() {
    with_file(SCRIPT, "# %% One\nprint a\n# %%\nprint b\nforever\n", async |window| {
        window.command("studio-run-outdated", 0);
        window.until(|shown| shown.view("*results*").len() == 5).await;
        let wanted = ["One", "a", "", "Line 3 running", "b"];
        assert_eq!(window.shown.view("*results*"), wanted);
        assert_eq!(window.shown.pane(), Some(("*results*", false)));
        assert_eq!(window.shown.texts(), Vec::<String>::new());
        // The view shows the running cell.
        assert_eq!(window.shown.points[&ViewId(0)], 3);
        window.command_in("*results*", "studio-interrupt", "One");
        window.until(|shown| shown.status[0].is_empty()).await;

        window.command_in("*results*", "studio-open", "KeyboardInterrupt");
        window.until(|shown| shown.went.is_some()).await;
        assert_eq!(window.shown.went, Some(17));
        window.command_in("*results*", "studio-fold", "a");
        window.until(|shown| shown.view("*results*")[1] != "a").await;
        assert_eq!(window.shown.view("*results*")[1], "Folded, 1 line");
        window.command_in("*results*", "studio-fold", "One");
        window.insert(15, "c");
        window.until(|shown| shown.view("*results*")[0] == "One outdated").await;
        window.command_in("*results*", "studio-run", "a");
        window.until(|shown| shown.view("*results*")[..2] == ["One", "ca"]).await;
        window.command_in("*results*", "studio-open", "");
        window.until(|shown| !shown.said.is_empty()).await;
        let reason = "This line does not belong to a cell or to a variable";
        assert_eq!(window.shown.said, [reason]);
    });
}

#[test]
fn the_variables_of_the_kernel_are_a_list() {
    with("```{python}\nprint a\n```\n", async |window| {
        window.command("studio-variables", 0);
        window.until(|shown| shown.pane().is_some()).await;
        assert_eq!(window.shown.pane(), Some(("*variables*", true)));
        assert_eq!(window.shown.view("*variables*"), ["No variables"]);
        window.command("studio-run", 15);
        window.until(|shown| shown.view("*variables*").len() == 4).await;
        let rows = window.shown.view("*variables*");
        let wanted =
            ["Name Type Size Value", "d DataFrame 4 x 1 a", "runs int 1", "1 more variable"];
        assert_eq!(rows, wanted);

        window.command_in("*variables*", "studio-open", &rows[2]);
        window.until(|shown| !shown.said.is_empty()).await;
        assert_eq!(window.shown.said, ["runs is not a table"]);
        window.command_in("*variables*", "studio-open", &rows[1]);
        window.until(|shown| shown.pane() == Some(("*table*", true))).await;
        let more = "The first 3 of 4 rows. RET loads more";
        assert_eq!(window.shown.view("*table*"), ["d 4 rows", "a", "1", "1", "1", more]);
        window.command_in("*table*", "studio-open", more);
        window.until(|shown| shown.view("*table*").iter().all(|line| line != more)).await;
        assert_eq!(window.shown.view("*table*"), ["d 4 rows", "a", "1", "1", "1", "1"]);

        // The next run reads both again.
        window.command("studio-run", 15);
        window.until(|shown| shown.view("*variables*")[2] == "runs int 2").await;
        window.until(|shown| shown.view("*table*").iter().any(|line| line == more)).await;
        window.tell(ToPlugin::Document(DocumentEvent::Closed { document: ID }));
        window.until(|shown| shown.views.is_empty()).await;
    });
}

#[test]
fn the_console_keeps_its_prompt_open() {
    with("Hi\n", async |window| {
        window.command("studio-console", 0);
        window.until(|shown| shown.pane().is_some() && shown.question.is_some()).await;
        assert_eq!(window.shown.pane(), Some(("*console*", false)));
        assert_eq!(window.shown.view("*console*"), ["No inputs"]);
        for (code, count) in [("value 1", 1), ("  ", 1), ("value 2", 2)] {
            window.answer(Some(code));
            window.until(|shown| shown.question.is_some()).await;
            assert_eq!(window.shown.question.as_ref().unwrap().1.len(), count);
        }
        window.until(|shown| shown.view("*console*").len() == 4).await;
        assert_eq!(window.shown.view("*console*"), [">>> value 1", "1", ">>> value 2", "2"]);
        assert_eq!(window.shown.points.values().collect::<Vec<_>>(), [&2]);
        window.answer(None);
        window.command_in("*console*", "studio-variables", "1");
        window.until(|shown| shown.pane() == Some(("*variables*", true))).await;
        assert_eq!(window.shown.question, None);
        window.command_in("*console*", "studio-open", "1");
        window.until(|shown| shown.question.is_some()).await;
        assert_eq!(window.shown.pane(), Some(("*console*", true)));
    });
}

#[test]
fn a_comparison_is_in_its_own_view() {
    let text = "```{python}\nlimit = 30\n```\n```{python}\nlimit\n```\n";
    with(text, async |window| {
        window.command("studio-compare", 45);
        window.until(|shown| !shown.said.is_empty()).await;
        let reason = "The line does not set a parameter, such as minutes = 40";
        assert_eq!(window.shown.said, [reason]);
        window.command("studio-compare", 12);
        window.until(|shown| shown.question.is_some()).await;
        assert_eq!(window.shown.label, "Other values for limit (now 30): ");
        window.answer(Some("10, 40"));
        window.until(|shown| shown.pane().is_some()).await;
        assert_eq!(window.shown.pane(), Some(("*compare*", false)));
        window.until(|shown| shown.status[0].is_empty()).await;
        let heads = "limit = 30 limit = 10 limit = 40";
        // The changed numbers are pieces of their own.
        let results = "limit is 30 limit is  10 limit is  40";
        assert_eq!(window.shown.view("*compare*"), [heads, "", "Line 4", results]);
        assert_eq!(window.shown.texts(), ["", "limit is 30"]);
        window.command_in("*compare*", "studio-open", results);
        window.until(|shown| shown.went.is_some()).await;
        assert_eq!(window.shown.went, Some(27));
        window.command_in("*compare*", "studio-open", heads);
        window.until(|shown| shown.said.len() == 2).await;
        assert_eq!(window.shown.said[1], "This line does not belong to a cell or to a variable");

        // Another parameter in the same line is not the one of the question.
        window.command("studio-compare", 12);
        window.until(|shown| shown.question.is_some()).await;
        window.insert(12, "a = 1\n");
        window.answer(Some("1"));
        window.until(|shown| shown.said.len() == 3).await;
        assert_eq!(window.shown.said[2], "The line does not set limit any more");
    });
}

#[test]
fn a_restart_ends_the_kernel() {
    with("```{python}\ncount\n```\n", async |window| {
        for wanted in ["1", "2"] {
            window.command("studio-run", 15);
            window.until(|shown| shown.status[0].is_empty() && shown.texts() == [wanted]).await;
        }
        window.command("studio-restart", 0);
        window.until(|shown| shown.status[1] == "1 outdated").await;
        window.command("studio-run", 15);
        window.until(|shown| shown.texts() == ["1"]).await;
        assert_eq!(window.shown.said, ["The next cell starts a new kernel"]);
        window.command("studio-fold", 15);
        window.until(|shown| shown.blocks[0].is_folded).await;
    });
}

#[test]
fn a_page_opens_from_the_file_and_from_the_console() {
    with("```{python}\npage <i>a</i>\n```\n", async |window| {
        window.command("studio-browse", 15);
        window.until(|shown| !shown.said.is_empty()).await;
        assert_eq!(window.shown.said, ["This result does not contain a page for the browser"]);
        window.command("studio-run", 15);
        window.until(|shown| shown.status[0] == "run").await;
        window.until(|shown| shown.status[0].is_empty()).await;
        let line = "Page, C-c C-o opens it in the browser";
        assert_eq!(window.shown.texts(), [line]);
        window.command("studio-browse", 15);
        window.until(|shown| shown.pages.len() == 1).await;
        assert!(window.shown.pages[0].contains("<i>a</i>"));

        window.command("studio-console", 15);
        window.until(|shown| shown.question.is_some()).await;
        window.answer(Some("page <i>b</i>"));
        window.until(|shown| shown.view("*console*").iter().any(|own| own == line)).await;
        window.command_in("*console*", "studio-browse", line);
        window.until(|shown| shown.pages.len() == 2).await;
        assert!(window.shown.pages[1].contains("<i>b</i>"));
    });
}

/// Runs a test with a document that is also on the disk.
fn with_document(text: &str, check: impl AsyncFnOnce(&mut Window, &Path)) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("a.qmd");
    fs::write(&file, text).unwrap();
    with_file(file.to_str().unwrap(), text, async |window| check(window, &file).await);
}

const DOCUMENT: &str = "```{python}\nprint a\n```\n\n```{python}\nprint b\n```\n";

#[test]
fn a_render_compares_its_results_with_the_ones_on_the_screen() {
    with_document(DOCUMENT, async |window, file| {
        window.command("studio-run-outdated", 0);
        window.until(|shown| shown.texts() == ["a", "b"] && shown.status[0].is_empty()).await;
        window.command("studio-render", 0);
        window.command("studio-render", 0);
        window.until(|shown| shown.said.len() == 2 && shown.status[0] == "run").await;
        assert_eq!(window.shown.unfinished.as_deref(), Some("a.qmd is being rendered"));
        window.until(|shown| shown.said.len() == 3 && shown.unfinished.is_none()).await;
        let done = "Rendered a.html, with the results on the screen";
        assert_eq!(window.shown.said, ["Rendering a.qmd", "a.qmd is already being rendered", done]);
        let notebook = file.with_extension("quarto_ipynb");
        assert!(!notebook.exists());

        // The first cell has another result on the disk, and the user has asked for the notebook.
        let text =
            format!("---\nkeep-ipynb: true\n---\n{}", DOCUMENT.replace("print a", "print c"));
        fs::write(file, text).unwrap();
        fs::write(&notebook, r#"{"cells": []}"#).unwrap();
        window.command("studio-render", 0);
        window.until(|shown| shown.said.len() == 5).await;
        assert_eq!(window.shown.said[4], "Rendered a.html", "the notebook is another one");
        assert!(notebook.exists());

        fs::remove_file(&notebook).unwrap();
        fs::write(file, DOCUMENT.replace("print a", "print c")).unwrap();
        window.command("studio-render", 0);
        window.until(|shown| shown.said.len() == 7).await;
        assert_eq!(window.shown.said[6], "Rendered a.html. Other results than here: line 1");
    });
}

#[test]
fn only_a_saved_document_is_rendered() {
    with_document(DOCUMENT, async |window, _| {
        window.tell(ToPlugin::Document(DocumentEvent::Saved { document: ID, is_saved: false }));
        window.command("studio-render", 0);
        window.until(|shown| shown.said == ["Save a.qmd first"]).await;
    });
    with_file("/work/notes/a.py", "# %%\nprint a\n", async |window| {
        window.command("studio-render", 0);
        window.until(|shown| shown.said == ["Quarto renders only .qmd files here"]).await;
    });
}

#[test]
fn the_output_of_a_failed_render_is_shown() {
    with_document("bad\n", async |window, file| {
        window.command("studio-render", 0);
        window.until(|shown| shown.pane() == Some(("*render*", false))).await;
        assert_eq!(window.shown.said, ["Rendering a.qmd", "a.qmd was not rendered"]);
        let words = "render a.qmd --no-execute-daemon --no-cache -M keep-ipynb:true 1 True";
        assert_eq!(
            window.shown.points.values().collect::<Vec<_>>(),
            [&1],
            "the error is at the end"
        );
        let mut lines = window.shown.view("*render*");
        lines.sort_unstable();
        assert_eq!(lines, ["ERROR: bad", words]);
        assert!(!file.with_extension("quarto_ipynb").exists());
    });
}

#[test]
fn an_interrupted_render_leaves_no_notebook() {
    with_document("forever\n", async |window, file| {
        let notebook = file.with_extension("quarto_ipynb");
        window.command("studio-render", 0);
        window.until_file(&notebook, true).await;
        window.command("studio-interrupt", 0);
        window.until(|shown| shown.said.len() == 2 && shown.status[0].is_empty()).await;
        assert_eq!(window.shown.said[1], "The render of a.qmd was stopped");
        assert!(!notebook.exists());

        // This also holds for a document that closes.
        window.command("studio-render", 0);
        window.until_file(&notebook, true).await;
        window.tell(ToPlugin::Document(DocumentEvent::Closed { document: ID }));
        window.until_file(&notebook, false).await;
    });
}

#[test]
fn a_rendered_page_opens_if_it_is_whole() {
    with_document("Hi\n", async |window, file| {
        window.command("studio-render", 0);
        window.until(|shown| shown.said.len() == 2).await;
        window.command("studio-browse", 0);
        window.until(|shown| shown.pages.len() == 1).await;
        assert!(window.shown.pages[0].starts_with("<img src='data:"));

        fs::write(file, "picture\n").unwrap();
        window.command("studio-render", 0);
        window.until(|shown| shown.said.len() == 4).await;
        window.command("studio-browse", 0);
        window.until(|shown| shown.said.len() == 5).await;
        assert!(window.shown.said[4].starts_with("a.html needs the files beside it"));
        assert_eq!(window.shown.pages.len(), 1);
    });
}

/// Runs the first cell without `ipykernel`, and answers the question.
async fn answer_offer(window: &mut Window, file: &Path, behavior: &str, is_confirmed: bool) {
    fs::write(file.with_file_name("uv.lock"), behavior).unwrap();
    window.kernel = "missing";
    window.command("studio-run", 15);
    window.until(|shown| shown.question.is_some()).await;
    assert_eq!(window.shown.texts(), ["old This cell did not run"]);
    let folder = file.parent().unwrap().file_name().unwrap().to_str().unwrap();
    let label = format!("Python does not have ipykernel. Run uv add --dev ipykernel in {folder}?");
    assert_eq!(window.shown.label, label);
    let (question, _) = window.shown.question.take().unwrap();
    window.tell(ToPlugin::Answered { question, answer: Some(Answer::Confirmed(is_confirmed)) });
}

#[test]
fn the_package_of_the_kernel_is_installed_after_a_question() {
    with_document(DOCUMENT, async |window, file| {
        answer_offer(window, file, "", false).await;
        // An answer of no runs nothing, and the next run brings the question again.
        answer_offer(window, file, "", true).await;
        window.until(|shown| shown.said.len() == 2 && shown.unfinished.is_none()).await;
        let said = ["Installing ipykernel", "Installed ipykernel. Run the cell again"];
        assert_eq!(window.shown.said, said);
        window.kernel = "plain";
        window.command("studio-run", 15);
        window.until(|shown| shown.texts() == ["a"]).await;
    });
}

#[test]
fn the_output_of_a_failed_installation_is_shown() {
    with_document(DOCUMENT, async |window, file| {
        answer_offer(window, file, "no network", true).await;
        window.until(|shown| shown.pane() == Some(("*install*", false))).await;
        assert_eq!(window.shown.said, ["Installing ipykernel", "ipykernel was not installed"]);
        let mut lines = window.shown.view("*install*");
        lines.sort_unstable();
        assert_eq!(lines, ["add --dev ipykernel", "error: no network"]);
    });
}

#[test]
fn an_installation_can_be_stopped() {
    with_document(DOCUMENT, async |window, file| {
        answer_offer(window, file, "forever", true).await;
        window.until(|shown| shown.status[0] == "run" && shown.unfinished.is_some()).await;
        assert_eq!(window.shown.unfinished.as_deref(), Some("ipykernel is being installed"));
        // Another run in the meantime does not start a second installation.
        window.command("studio-run", 15);
        window.until(|shown| shown.said.len() == 2).await;
        assert_eq!(window.shown.said[1], "ipykernel is not installed yet");
        window.command("studio-interrupt", 0);
        window.until(|shown| shown.said.len() == 3 && shown.unfinished.is_none()).await;
        assert_eq!(window.shown.said[2], "The installation of ipykernel was stopped");
    });
}

#[test]
fn the_python_of_the_system_is_never_changed() {
    with_document(DOCUMENT, async |window, _| {
        window.kernel = "missing";
        window.command("studio-run", 15);
        window.until(|shown| !shown.said.is_empty()).await;
        assert!(
            window.shown.said[0].starts_with("Python does not have the package ipykernel. Create")
        );
        assert_eq!(window.shown.question, None);
    });
}
