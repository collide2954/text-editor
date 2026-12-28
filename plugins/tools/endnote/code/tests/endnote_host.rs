//! Tests of the plugin as WebAssembly in a real host, with the keys of the editor and with files on this
//! computer.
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
const SIZE: (usize, usize) = (40, 110);
const PDF: &[u8] = b"%PDF-1.7 test";
const RIGHTS: &str = "Allow the EndNote plugin from endnote.tar.gz to use browser, ";

/// The paths of the host and of the component of this build.
fn built() -> &'static [PathBuf; 2] {
    static BUILT: OnceLock<[PathBuf; 2]> = OnceLock::new();
    BUILT.get_or_init(|| {
        [
            build("--workspace --bin text-editor-host", "text-editor-host"),
            build(
                "--package wasm-plugin-endnote --lib --target wasm32-wasip2",
                "wasm_plugin_endnote",
            ),
        ]
    })
}

/// Builds a target, and returns its program or component.
fn build(arguments: &str, target: &str) -> PathBuf {
    let mut cargo = Command::new(env!("CARGO"));
    cargo.args(["build", "--locked", "--message-format", "json"]).args(arguments.split(' '));
    let output = cargo.stderr(Stdio::inherit()).output().unwrap();
    assert!(output.status.success());
    let messages = output.stdout.split(|byte| *byte == b'\n').filter(|line| !line.is_empty());
    let mut messages = messages.map(|line| serde_json::from_slice::<Value>(line).unwrap());
    let own = messages.find(|own| own["target"]["name"] == target && own["filenames"].is_array());
    let own = own.unwrap();
    let files = own["filenames"].as_array().unwrap().iter().filter_map(Value::as_str);
    let is_program = |file: &&Path| {
        file.extension() == Some("wasm".as_ref())
            || own["executable"].as_str().map(Path::new) == Some(file)
    };
    files.map(Path::new).find(is_program).unwrap().to_owned()
}

/// A library, a project and the data of an editor.
struct Place {
    library: TempDir,
    project: TempDir,
    data: TempDir,
}

impl Place {
    fn new() -> Self {
        let [library, project, data] = std::array::from_fn(|_| tempfile::tempdir().unwrap());
        let folder = library.path().join("Papers.Data");
        fs::create_dir_all(folder.join("sdb")).unwrap();
        fs::create_dir_all(folder.join("PDF/0123456789")).unwrap();
        fs::copy("tests/library/Papers.enl", library.path().join("Papers.enl")).unwrap();
        fs::copy("tests/library/Papers.Data/sdb/sdb.eni", folder.join("sdb/sdb.eni")).unwrap();
        fs::write(folder.join("PDF/0123456789/Garcia 2019.pdf"), PDF).unwrap();
        fs::create_dir(project.path().join(".git")).unwrap();
        fs::write(project.path().join("a.qmd"), "---\nbibliography: refs.bib\n---\nDunes\n")
            .unwrap();
        let files = [
            ("plugin.toml", fs::read("../plugin.toml").unwrap()),
            ("endnote.wasm", fs::read(&built()[1]).unwrap()),
        ];
        let package = pack(&files.map(|(name, file)| (name.into(), file)).into()).unwrap().1;
        fs::write(data.path().join("endnote.tar.gz"), package).unwrap();
        Self { library, project, data }
    }

    /// Returns the names and the content of all files of the library.
    fn content(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut folders = vec![self.library.path().to_owned()];
        let mut files = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    files.push((path.clone(), fs::read(&path).unwrap()));
                }
            }
        }
        files.sort();
        files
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
    /// Whether the host does not have the plugin from an earlier session.
    is_new: bool,
    /// Whether the window and the host have the plugin.
    is_ready: bool,
    /// The pages for the browser.
    pages: Vec<Vec<u8>>,
}

impl Window {
    /// Opens the document of the project.
    fn new(place: &Place) -> Self {
        let data = place.data.path();
        // The host keeps the plugin for the next session, and then the window does not send it.
        let is_new = !data.join("host").exists();
        let (sender, news) = channel();
        let own_sender = sender.clone();
        let settings = Settings::new(&data.join("settings"));
        let package = data.join("endnote.tar.gz");
        let (plugins, active) = Plugins::start(data, settings, Some(&package), move |news| {
            let _ = own_sender.send(Heard::Plugins(news));
        });
        let mut host = Command::new(&built()[0]);
        host.env("TEXT_EDITOR_DATA", data.join("host"));
        let connection = Connection::start(
            || Ok(host),
            move |news| {
                let _ = sender.send(Heard::Host(news));
            },
        );
        let session = Session::new();
        let mut window =
            Self { session, connection, plugins, news, is_new, is_ready: false, pages: Vec::new() };
        let effects = window.session.editor.set_plugins(active.plugins);
        window.take(effects);
        let effects = window.session.editor.set_size(SIZE.0, SIZE.1);
        window.take(effects);
        let path = place.project.path().join("a.qmd");
        let effects = window.session.editor.open(path.to_str().unwrap());
        window.take(effects);
        window.wait(|screen| lines(screen).iter().any(|line| line.starts_with("Dunes")));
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
                Effect::OpenPage(_, page) => self.pages.push(page),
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

    fn write(&mut self, text: &str) {
        self.session.write(text);
        self.perform();
    }

    fn run(&mut self, command: &str) {
        self.press("M-x");
        self.write(command);
        self.press("RET");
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
            self.hear(&format!("{:?} {:#?} {:#?}", screen.bottom, lines(&screen), pane(&screen)));
        }
    }

    fn wait_for_bottom(&mut self, text: &str) {
        self.wait(|screen| screen.minibuffer().starts_with(text));
    }

    /// Waits until the prompt offers a choice.
    fn wait_for_choice(&mut self, name: &str) {
        while !self.session.editor.offers().iter().any(|(own, _)| own == name) {
            self.hear(&format!("{:?}", self.session.editor.offers()));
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
                self.is_ready |= match news {
                    PluginNews::Package(_) => true,
                    PluginNews::Contents(_) => !self.is_new,
                    _ => false,
                };
                editor.hear_plugins(news)
            }
        };
        self.take(effects);
    }

    /// Selects the library in the prompt of the plugin.
    fn select(&mut self, place: &Place) {
        self.wait_for_bottom("Folder with the EndNote library (EndNote can read it from now on): ");
        self.write(place.library.path().to_str().unwrap());
        self.press("RET");
    }
}

/// Returns the visible lines of the file or of the view.
fn lines(screen: &Screen) -> Vec<String> {
    screen.rows.iter().map(line).collect()
}

/// Returns the visible lines of the pane below the file.
fn pane(screen: &Screen) -> Vec<String> {
    screen.documentation.as_ref().map_or_default(|pane| pane.rows.iter().map(line).collect())
}

fn has(lines: &[String], text: &str) -> bool {
    lines.iter().any(|line| line.contains(text))
}

#[test]
fn the_list_shows_a_library_and_its_pdf() {
    let place = Place::new();
    let before = place.content();
    let mut window = Window::new(&place);
    window.run("endnote");
    window.wait_for_bottom(RIGHTS);
    window.press("C-c y");
    window.select(&place);
    let screen = window.wait(|screen| has(&lines(screen), "Institute of Water"));
    assert!(has(&lines(&screen), "Garcia & M\u{fc}ller"));
    window.press("/");
    window.wait_for_bottom("Filter by author");
    window.write("river 2019 journal");
    window.wait(|screen| {
        has(&lines(screen), "Garcia & M\u{fc}ller") && !has(&lines(screen), "Institute of Water")
    });
    window.wait_for_choice("river 2019 journal");
    window.press("RET");
    window.wait(|screen| !screen.bottom.starts_with("Filter"));
    window.press("RET");
    window.wait(|screen| has(&pane(screen), "garcia2019growth"));
    window.press("o");
    while window.pages.is_empty() {
        window.hear("no page");
    }
    assert_eq!(window.pages, [PDF]);
    window.run("endnote-check");
    let screen = window.wait(|screen| has(&lines(screen), "Missing details"));
    for text in ["The same DOI", "Similar titles, the same year", "without university"] {
        assert!(has(&lines(&screen), text), "{text}");
    }
    drop(window);
    // The plugin did not write to the library.
    assert_eq!(place.content(), before);
}

#[test]
fn a_citation_is_saved_in_the_document_and_in_the_bib_file() {
    let place = Place::new();
    let mut window = Window::new(&place);
    window.press("M-> C-b C-c [");
    window.wait_for_bottom("Trust the project");
    window.press("C-c y");
    window.wait_for_bottom(RIGHTS);
    window.press("C-c y");
    window.select(&place);
    window.wait_for_bottom("Cite: ");
    window.write("osei");
    window.wait_for_choice("osei2011dunes");
    window.press("RET");
    let screen = window.wait(|screen| has(&lines(screen), "Dunes [@osei2011dunes]"));
    assert_eq!(screen.bottom, "EndNote has changed refs.bib");
    window.press("C-x C-s");
    let document = place.project.path().join("a.qmd");
    while !fs::read_to_string(&document).unwrap().ends_with("Dunes [@osei2011dunes]\n") {
        window.hear("the document is not saved");
    }
    window.press("C-x b");
    window.write("refs.bib");
    window.press("RET");
    window.wait(|screen| has(&lines(screen), "@incollection{osei2011dunes,"));
    window.press("C-x C-s");
    let bib = place.project.path().join("refs.bib");
    while !bib.exists() {
        window.hear("the .bib file is not saved");
    }
    assert!(fs::read_to_string(bib).unwrap().contains("booktitle = {Deserts of the world}"));
    drop(window);

    // The library is there again after a restart, without a question.
    let mut window = Window::new(&place);
    window.run("endnote");
    let screen = window.wait(|screen| {
        has(&lines(screen), "Institute of Water") || screen.bottom.starts_with("Folder")
    });
    assert!(has(&lines(&screen), "Osei"), "{}", screen.bottom);
}
