//! A plugin in WebAssembly that follows a file, with a real host and the real editor.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use text_editor_plugin::Package;
use text_editor_protocol::Call;
use text_editor_window::{
    Code, Connection, Contents, Editor, Effect, News, PluginNews, Row, Screen,
};

const LONG: Duration = Duration::from_secs(60);
const COMMANDS: &str = "rights = []\nfiles = ['md']\n\
    [[command]]\nname = 'fixture-count'\nhelp = 'Counts the words'\nfiles = true\nkeys = ['C-c C-c']\n\
    [[command]]\nname = 'fixture-lines'\nhelp = 'Lists the lines'\nfiles = true\n\
    [[command]]\nname = 'fixture-go'\nhelp = 'Goes to the line'\nviews = ['lines']\nkeys = ['RET']\n";

struct Window {
    editor: Editor,
    connection: Connection,
    news: Receiver<News>,
}

impl Window {
    fn open(data: &Path, package: Vec<u8>, file: &Path) -> Self {
        let (sender, news) = channel();
        let mut host = Command::new(shared::HOST);
        host.env("TEXT_EDITOR_DATA", data.join("host"));
        let connection = Connection::start(|| Ok(host), move |news| drop(sender.send(news)));
        let mut window = Self { editor: Editor::default(), connection, news };
        let code = Code::new(&Package::read(&package).unwrap().manifest).unwrap();
        let contents = Contents { code: vec![code], ..Contents::default() };
        let plugins = vec![shared::version(&package)];
        let active = PluginNews::Active { plugins, contents, message: String::new() };
        for news in [active, PluginNews::Package(package)] {
            let effects = window.editor.hear_plugins(news);
            window.perform(effects);
        }
        window.editor.set_size(20, 80);
        let effects = window.editor.open(file.to_str().unwrap());
        window.perform(effects);
        window
    }

    fn perform(&self, effects: Vec<Effect>) {
        for effect in effects {
            if let Effect::Send(request) = effect {
                self.connection.send(request);
            }
        }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            let effects = self.editor.press(key.parse().unwrap());
            self.perform(effects);
        }
    }

    fn draw(&mut self) -> Screen {
        let screen = self.editor.screen(20, 80);
        let effects = self.editor.after_screen();
        self.perform(effects);
        screen
    }

    /// Handles the news of the host until the window is as expected.
    fn wait(&mut self, is_done: impl Fn(&Screen) -> bool) -> Screen {
        loop {
            let screen = self.draw();
            if is_done(&screen) {
                return screen;
            }
            let effects = match self.news.recv_timeout(LONG) {
                Ok(News::Reply(reply)) => self.editor.receive(reply),
                Ok(News::Event(event)) => self.editor.hear(event),
                other => panic!("{other:?}: {screen:#?}"),
            };
            self.perform(effects);
        }
    }
}

fn rows(screen: &Screen) -> Vec<String> {
    screen.rows.iter().map(Row::text).collect()
}

#[test]
fn a_plugin_adds_to_a_file_after_a_yes() {
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("a.md");
    fs::write(&file, "One two\n\nthree\n").unwrap();
    let mut window = Window::open(data.path(), shared::fixture("1.0.0", COMMANDS), &file);
    window.wait(|screen| screen.mode.name == "a.md");
    window.press("C-c C-c");
    let screen = window.wait(|screen| screen.bottom.contains("C-c y"));
    let question = "Allow the Fixture plugin to use .md files? C-c y for yes, C-c n for no";
    assert_eq!(screen.bottom, question);
    let help = screen.documentation.unwrap().lines().join("\n");
    assert!(help.contains(".md files   The text of these files while they are"), "{help}");

    window.press("C-c y");
    let screen = window.wait(|screen| screen.rows.iter().any(|row| row.is_block));
    assert_eq!(rows(&screen), ["One two", "3 words", "", "", "", "", "", "three", ""]);
    let parts: Vec<_> = screen.rows.iter().map(|row| row.pictures.len()).collect();
    assert_eq!(parts, [0, 0, 1, 1, 1, 1, 0, 0, 0]);
    let screen = window.wait(|screen| !screen.mode.notes.is_empty());
    assert_eq!(screen.mode.language, "Text:counted Wrap");
    assert_eq!(screen.mode.notes, ["15 characters"]);

    window.press("RET");
    let color =
        |screen: &Screen| screen.rows[3].pictures.first().map(|row| row.picture.pixels()[3]);
    let screen = window.wait(|screen| color(screen) == Some(85));
    assert_eq!(rows(&screen)[..3], ["", "One two", "3 words"]);

    window.press("M-x f i x t u r e - l i n e s RET");
    let screen = window.wait(|screen| screen.documentation.is_some());
    assert_eq!(screen.documentation.unwrap().lines(), ["One two", "three"]);
    window.press("down RET");
    window.wait(|screen| screen.mode.place == Some((4, 1)));
    window.connection.send(text_editor_protocol::Request {
        id: 0,
        call: Call::StopPlugin { plugin: "fixture".into() },
    });
    let screen = window.wait(|screen| screen.bottom == "Fixture has stopped");
    assert_eq!(rows(&screen), ["", "One two", "", "three", ""]);
    assert_eq!((screen.mode.language.as_str(), screen.documentation), ("Text Wrap", None));
}
