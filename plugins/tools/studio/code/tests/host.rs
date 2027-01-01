//! Tests of the plugin as WebAssembly in a real host, with the keys of the editor. Only Python and its
//! kernel are made up.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

#[path = "../../../../../crates/text-editor-window/tests/session/mod.rs"]
mod session;

use std::fs;
use std::mem::take;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use serde_json::Value;
use tempfile::TempDir;
use text_editor_plugin::pack;
use text_editor_window::{Connection, Effect, News, PluginNews, Plugins, Screen, Settings};

use session::{Session, line};

/// Is long enough for a computer that does much else.
const PATIENCE: Duration = Duration::from_secs(120);
/// The rows and the cells of the window.
const SIZE: (usize, usize) = (30, 96);
const ENVIRONMENT: [&str; 2] =
    if cfg!(windows) { ["Scripts", "python.exe"] } else { ["bin", "python"] };

/// The files of this build.
struct Built {
    host: PathBuf,
    python: PathBuf,
    plugin: PathBuf,
}

fn built() -> &'static Built {
    static BUILT: OnceLock<Built> = OnceLock::new();
    BUILT.get_or_init(|| {
        let programs = build("--package text-editor-host --bins --test made_up_python");
        let plugin = build("--lib --target wasm32-wasip2");
        let find = |files: &[(String, PathBuf)], target: &str| {
            files.iter().find(|(name, _)| name == target).unwrap().1.clone()
        };
        Built {
            host: find(&programs, "text-editor-host"),
            python: find(&programs, "made_up_python"),
            plugin: find(&plugin, "wasm_plugin_studio"),
        }
    })
}

/// Builds targets of the plugin, and returns their names with their programs or components.
fn build(arguments: &str) -> Vec<(String, PathBuf)> {
    let mut cargo = Command::new(env!("CARGO"));
    cargo.args([
        "build",
        "--locked",
        "--message-format",
        "json",
        "--package",
        "wasm-plugin-studio",
    ]);
    let output = cargo.args(arguments.split(' ')).stderr(Stdio::inherit()).output().unwrap();
    assert!(output.status.success());
    let messages = output.stdout.split(|byte| *byte == b'\n').filter(|line| !line.is_empty());
    let file = |message: Value| {
        let files = message["filenames"].as_array()?.iter().filter_map(Value::as_str);
        let component = files.map(Path::new).find(|file| file.extension() == Some("wasm".as_ref()));
        let file = message["executable"].as_str().map(Path::new).or(component)?;
        Some((message["target"]["name"].as_str()?.to_owned(), file.to_owned()))
    };
    messages.filter_map(|line| file(serde_json::from_slice(line).unwrap())).collect()
}

/// A project with a virtual environment, whose Python is made up.
struct Project(TempDir);

impl Project {
    fn new() -> Self {
        let project = Self(tempfile::tempdir().unwrap());
        let [folder, python] = ENVIRONMENT;
        let folder = project.0.path().join(".venv").join(folder);
        fs::create_dir_all(&folder).unwrap();
        fs::copy(&built().python, folder.join(python)).unwrap();
        fs::write(project.0.path().join(".venv/pyvenv.cfg"), "").unwrap();
        project
    }
}

enum Heard {
    Host(News),
    Plugins(PluginNews),
}

struct Window {
    session: Session,
    connection: Connection,
    plugins: Plugins,
    news: Receiver<Heard>,
    /// Whether the window and the host have the plugin.
    is_ready: bool,
    /// The pages for the browser.
    pages: Vec<String>,
    _data: TempDir,
}

impl Window {
    /// Opens a new file of a project with this text.
    fn new(project: &Path, text: &str) -> Self {
        fs::create_dir(project.join(".git")).unwrap();
        let path = project.join("a.qmd");
        fs::write(&path, text).unwrap();
        let data = tempfile::tempdir().unwrap();
        let files = [
            ("plugin.toml", fs::read("../plugin.toml").unwrap()),
            ("studio.wasm", fs::read(&built().plugin).unwrap()),
        ];
        let package = data.path().join("studio.tar.gz");
        fs::write(&package, pack(&files.map(|(name, file)| (name.into(), file)).into()).unwrap().1)
            .unwrap();
        let (sender, news) = channel();
        let own_sender = sender.clone();
        let settings = Settings::new(&data.path().join("settings"));
        let (plugins, active) =
            Plugins::start(data.path(), settings, Some(&package), move |news| {
                let _ = own_sender.send(Heard::Plugins(news));
            });
        let mut host = Command::new(&built().host);
        // The computer can have another Python.
        host.env("TEXT_EDITOR_DATA", data.path().join("host")).env("PATH", "");
        let connection = Connection::start(
            || Ok(host),
            move |news| {
                let _ = sender.send(Heard::Host(news));
            },
        );
        let session = Session::new();
        let mut window = Self {
            session,
            connection,
            plugins,
            news,
            is_ready: false,
            pages: Vec::new(),
            _data: data,
        };
        let effects = window.session.editor.set_plugins(active.plugins);
        window.take(effects);
        let effects = window.session.editor.set_size(SIZE.0, SIZE.1);
        window.take(effects);
        let effects = window.session.editor.open(path.to_str().unwrap());
        window.take(effects);
        window.wait(|screen| screen.rows.iter().any(|row| line(row).starts_with("```")));
        while !window.is_ready {
            window.hear("no plugin");
        }
        window
    }

    fn take(&mut self, effects: Vec<Effect>) {
        self.session.take(effects);
        self.perform();
    }

    fn perform(&mut self) {
        for call in take(&mut self.session.calls) {
            self.connection.send(call);
        }
        for effect in take(&mut self.session.effects) {
            match effect {
                Effect::Plugins(job) => self.plugins.send(job),
                Effect::OpenPage(_, page) => self.pages.push(String::from_utf8(page).unwrap()),
                _ => {}
            }
        }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.session.press(key);
            self.perform();
        }
    }

    /// Runs the cell at the cursor for the first time, and answers yes to each question.
    fn run(&mut self) {
        self.press("C-c C-c");
        for question in [
            "Trust the project",
            "Allow the Studio plugin from studio.tar.gz to use local, browser, ",
            "Allow the Studio plugin from studio.tar.gz to run python, quarto, pixi, uv and poetry?",
        ] {
            self.wait(|screen| screen.minibuffer().starts_with(question));
            self.press("C-c y");
        }
    }

    /// Handles the messages of the host until the screen is as expected.
    fn wait(&mut self, is_done: impl Fn(&Screen) -> bool) -> Screen {
        loop {
            let effects = self.session.editor.after_screen();
            self.take(effects);
            let screen = self.session.editor.screen(SIZE.0, SIZE.1);
            if is_done(&screen) {
                return screen;
            }
            self.hear(&format!(
                "{} {:?} {:?}",
                screen.minibuffer(),
                results(&screen),
                pane(&screen)
            ));
        }
    }

    /// Handles the next message, or fails with the state of the screen.
    fn hear(&mut self, state: &str) {
        let heard =
            self.news.recv_timeout(PATIENCE).unwrap_or_else(|error| panic!("{error} {state}"));
        let editor = &mut self.session.editor;
        let effects = match heard {
            Heard::Host(News::Reply(reply)) => editor.receive(reply),
            Heard::Host(News::Event(event)) => editor.hear(event),
            Heard::Host(News::Closed(reason)) => panic!("{reason}"),
            Heard::Plugins(news) => {
                // The window has the commands of the plugin before it sends the package.
                self.is_ready |= matches!(news, PluginNews::Package(_));
                editor.hear_plugins(news)
            }
        };
        self.take(effects);
    }

    fn wait_for(&mut self, wanted: &[&str]) {
        self.wait(|screen| results(screen) == wanted);
    }
}

/// Returns the name of the pane and its visible lines.
fn pane(screen: &Screen) -> (&str, Vec<String>) {
    let pane = screen.documentation.as_ref();
    pane.map_or_default(|pane| (&*pane.mode.name, pane.rows.iter().map(line).collect()))
}

/// Returns the visible lines of the results.
fn results(screen: &Screen) -> Vec<String> {
    screen.rows.iter().filter(|row| row.is_block).map(line).collect()
}

#[test]
fn a_cell_runs_from_its_keys_to_the_result_below_it() {
    let project = Project::new();
    let mut window = Window::new(
        project.0.path(),
        "```{python}\nprint a\nforever\n```\n\n```{python}\nvalue 1\n```\n",
    );
    window.press("down down");
    window.run();
    window.wait_for(&["a"]);
    window.press("C-c C-i");
    window.wait_for(&["a", "KeyboardInterrupt"]);
    window.press("M-> up up C-c C-c");
    window.wait_for(&["a", "KeyboardInterrupt", "1"]);
}

#[test]
fn the_result_is_below_the_last_row_of_a_wrapped_line() {
    let project = Project::new();
    let words = "word ".repeat(20);
    let text = format!("```{{python}}\nprint {}\n```\n\n{words}\n", words.trim_end());
    let mut window = Window::new(project.0.path(), &text);
    window.press("down");
    window.run();
    let screen = window.wait(|screen| !results(screen).is_empty());
    let rows: Vec<_> = screen.rows.iter().map(|row| (row.line, row.is_block)).collect();
    let first_block = rows.iter().position(|(_, is_block)| *is_block).unwrap();
    assert_eq!(rows[..first_block], [(1, false), (2, false), (2, false), (3, false)]);
    assert_eq!(rows.iter().filter(|row| **row == (5, false)).count(), 2);
    assert!(screen.mode.language.ends_with(" Wrap"), "{}", screen.mode.language);
}

#[test]
fn the_console_and_the_variables_are_below_the_file() {
    let project = Project::new();
    let mut window = Window::new(project.0.path(), "```{python}\nvalue 1\n```\n");
    window.run();
    window.wait_for(&["1"]);
    window.press("C-c C-z");
    window.wait(|screen| screen.bottom == "Python: ");
    window.session.write("value 2");
    window.press("RET");
    window.wait(|screen| pane(screen) == ("*console*", vec![">>> value 2".into(), "2".into()]));
    window.wait(|screen| screen.bottom == "Python: ");
    window.press("up");
    assert_eq!(window.wait(|_| true).bottom, "Python: value 2");
    window.press("C-g C-c C-w");
    let list = window.wait(|screen| pane(screen).0 == "*variables*" && pane(screen).1.len() == 4);
    assert_eq!(pane(&list).1[1], "d                 DataFrame     4 x 1       a");
    window.press("down RET");
    let table = window.wait(|screen| pane(screen).0 == "*table*");
    assert_eq!(pane(&table).1[0], "d  4 rows");
    window.press("q");
    window.wait(|screen| screen.documentation.is_none());
}

#[test]
fn a_page_opens_in_the_browser_and_quarto_renders_the_document() {
    let project = Project::new();
    let [folder, python] = ENVIRONMENT;
    let folder = project.0.path().join(".venv").join(folder);
    // Without a connection for a kernel, the program only ends.
    fs::copy(folder.join(python), folder.join(python.replace("python", "quarto"))).unwrap();
    let text = "```{python}\npage <i>a</i>\n```\n";
    let mut window = Window::new(project.0.path(), text);
    window.run();
    window.wait_for(&["Page, C-c C-o opens it in the browser"]);
    window.press("C-c C-o");
    while window.pages.is_empty() {
        window.hear("no page");
    }
    assert!(window.pages[0].contains("<i>a</i>"));
    window.press("C-c C-e");
    window.wait(|screen| screen.bottom == "Rendered a.qmd");
}

#[test]
fn the_values_of_a_comparison_stay_above_its_results() {
    let project = Project::new();
    let text = "```{python}\nvalue 1\n```\n\n```{python}\nlimit = 1\n```\n\n```{python}\nlimit # rows\n```\n";
    let mut window = Window::new(project.0.path(), text);
    window.run();
    window.wait_for(&["1"]);
    window.press("down down down down down C-c C-v");
    window.wait(|screen| screen.bottom == "Other values for limit (now 1): ");
    // The new result does not fit in the pane.
    window.session.write("40");
    window.press("RET");
    let is_long =
        |screen: &Screen| pane(screen).1.last().is_some_and(|line| line.ends_with(" row"));
    let screen = window.wait(is_long);
    assert_eq!(pane(&screen).0, "*compare*");
    assert_eq!(pane(&screen).1[0], "limit = 1    limit = 40");
}

#[test]
fn code_with_many_brackets_does_not_end_the_plugin() {
    let project = Project::new();
    let deep = "(".repeat(5000) + "1" + &")".repeat(5000);
    let text = format!("```{{python}}\nvalue 1\n```\n\n```{{python}}\n{deep}\n```\n");
    let mut window = Window::new(project.0.path(), &text);
    window.run();
    window.wait_for(&["1"]);
}

#[test]
fn a_project_without_python_is_named() {
    let project = tempfile::tempdir().unwrap();
    let mut window = Window::new(project.path(), "```{python}\nvalue 1\n```\n");
    window.run();
    window.wait(|screen| {
        screen.minibuffer().starts_with("This project does not have an environment with Python")
    });
    window.wait_for(&["This cell did not run"]);
}
