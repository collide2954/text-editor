//! Tests of the plugin in the real window, with the keys of the editor. Time passes only while the
//! plugin waits.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

#[path = "../../../../../crates/text-editor-window/tests/session/mod.rs"]
mod session;

use std::time::Duration;

use text_editor_interface::{FromPlugin, ToPlugin, decode, encode};
use text_editor_plugin::Manifest;
use text_editor_protocol::{Answer, Call, Event, PluginVersion};
use text_editor_window::{Code, Contents, DEFAULT_KEYS, PluginNews, Row};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{advance, sleep};
use wasm_plugin_which_key::{PAUSE, run};

use session::Session;

const MOMENT: Duration = Duration::from_millis(1);
/// The time between two keys of a sequence that the user knows.
const FAST: Duration = Duration::from_millis(200);

struct Window {
    session: Session,
    to_plugin: UnboundedSender<ToPlugin>,
    from_plugin: UnboundedReceiver<FromPlugin>,
    size: (usize, usize),
}

impl Window {
    fn new(rows: usize, cells: usize) -> Self {
        let manifest = Manifest::read(include_str!("../../plugin.toml")).unwrap();
        let version = PluginVersion { id: manifest.id.clone(), ..PluginVersion::default() };
        let code = Code::new(&manifest).unwrap();
        assert_eq!(code.rights, [], "the plugin starts without a question");
        let contents = Contents { code: vec![code], ..Contents::default() };
        let mut session = Session::with("text");
        let news = PluginNews::Active { plugins: vec![version], contents, message: String::new() };
        let effects = session.editor.hear_plugins(news);
        session.take(effects);
        let effects = session.editor.set_size(rows, cells);
        session.take(effects);
        session.calls.clear();
        let (to_plugin, messages) = unbounded_channel();
        let (editor, from_plugin) = unbounded_channel();
        tokio::spawn(run(messages, editor));
        Self { session, to_plugin, from_plugin, size: (rows, cells) }
    }

    /// Draws a frame, and brings the messages between the window and the plugin.
    async fn draw(&mut self) -> Vec<String> {
        let effects = self.session.editor.after_screen();
        self.session.take(effects);
        for request in std::mem::take(&mut self.session.calls) {
            match request.call {
                Call::StartPlugin { .. } => self.session.reply(request.id, Ok(Answer::Done)),
                Call::ToPlugin { message, .. } => {
                    self.to_plugin.send(decode(&message).unwrap()).unwrap();
                }
                _ => {}
            }
        }
        // The plugin runs while this waits.
        for call in std::mem::take(&mut self.session.calls) {
            if let Call::ToPlugin { message, .. } = call.call {
                self.to_plugin.send(decode(&message).unwrap()).unwrap();
            }
        }
        sleep(MOMENT).await;
        while let Ok(message) = self.from_plugin.try_recv() {
            let message = encode(&message).unwrap();
            let event = Event::FromPlugin { plugin: "which-key".into(), message };
            let effects = self.session.editor.hear(event);
            self.session.take(effects);
        }
        self.list()
    }

    fn rows(&mut self) -> Vec<Row> {
        self.session.editor.screen(self.size.0, self.size.1).guide
    }

    fn list(&mut self) -> Vec<String> {
        self.rows().iter().map(text).collect()
    }

    fn note(&mut self) -> String {
        self.session.editor.screen(self.size.0, self.size.1).note
    }

    async fn press(&mut self, keys: &str) -> Vec<String> {
        for key in keys.split(' ') {
            self.session.press(key);
            self.draw().await;
        }
        self.list()
    }

    /// Presses keys, and waits until the list is due.
    async fn open(&mut self, keys: &str) -> Vec<String> {
        assert_eq!(self.press(keys).await, NONE);
        sleep(PAUSE).await;
        self.draw().await
    }
}

const NONE: [String; 0] = [];

fn text(row: &Row) -> String {
    let mut text = String::new();
    for piece in &row.pieces {
        text = format!("{text:0$}{1}", piece.cell, piece.text);
    }
    text
}

#[tokio::test(start_paused = true)]
async fn the_list_opens_after_a_pause() {
    let mut window = Window::new(24, 80);
    window.press("C-x").await;
    sleep(PAUSE.saturating_sub(10 * MOMENT)).await;
    assert_eq!(window.draw().await, NONE);
    advance(10 * MOMENT).await;
    let list = window.draw().await;
    assert_eq!(
        list,
        [
            "+  balance-panes        b  switch-file    o  other-pane       C-c  quit",
            "0  close-pane           d  dired          p  4 keys           C-f  open-file",
            "1  close-other-panes    g  git-status     s  save-all         C-j  dired-jump",
            "2  split-below          h  select-all     t  open-terminal    C-s  save",
            "3  split-right          k  close-file     v  2 keys           C-w  save-as",
        ]
    );
    assert_eq!(window.note(), "");
    assert_eq!(window.press("C-g").await, NONE);
    assert_eq!(window.press("C-x").await, NONE, "the next sequence has its own pause");
}

#[tokio::test(start_paused = true)]
async fn fast_keys_show_nothing() {
    let mut window = Window::new(24, 80);
    for keys in ["C-x C-s", "C-x v a", "M-g g"] {
        for key in keys.split(' ') {
            window.press(key).await;
            sleep(FAST).await;
            assert_eq!(window.draw().await, NONE, "{keys}");
        }
        window.press("C-g").await;
    }
    sleep(2 * PAUSE).await;
    assert_eq!(window.draw().await, NONE);
}

#[tokio::test(start_paused = true)]
async fn an_open_list_follows_the_keys_at_once() {
    let mut window = Window::new(24, 80);
    window.open("C-x").await;
    assert_eq!(window.press("v").await, ["a  git-stage    c  git-commit"]);
    assert_eq!(window.press("C-g").await, NONE);
    assert_eq!(
        window.open("C-x p").await,
        [
            "f  open-file-in-project    r  replace-in-project",
            "g  search-project          s  search-symbols",
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn each_key_of_the_editor_is_in_the_list() {
    let mut starts: Vec<_> =
        DEFAULT_KEYS.iter().filter_map(|(keys, _)| Some(keys.rsplit_once(' ')?.0)).collect();
    starts.sort_unstable();
    starts.dedup();
    for start in ["C-x", "C-c", "C-h", "M-g", "C-x p"] {
        assert!(starts.contains(&start), "{start}");
    }
    for start in starts {
        let mut window = Window::new(40, 120);
        window.open(start).await;
        let rows = window.rows();
        let parts: Vec<_> = rows.iter().flat_map(|row| &row.pieces).collect();
        let list: Vec<_> = parts.chunks(2).map(|pair| (&*pair[0].text, &*pair[1].text)).collect();
        for (keys, command) in DEFAULT_KEYS {
            let rest = keys.strip_prefix(start).and_then(|rest| rest.strip_prefix(' '));
            let Some(rest) = rest else { continue };
            let is_own = |(own, text): &(&str, &str)| match rest.split_once(' ') {
                Some((key, _)) => *own == key && text.contains("key"),
                None => (*own, *text) == (rest, command.name()),
            };
            assert!(list.iter().any(is_own), "{keys} is not in {list:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_long_list_has_pages() {
    let mut window = Window::new(12, 60);
    let first = window.open("C-x").await;
    assert_eq!(first.len(), 3);
    assert_eq!(window.note(), "1 of 3, C-h n shows the next page");
    let second = window.press("C-h n").await;
    assert_eq!((second.len(), window.note()), (3, "2 of 3, C-h n shows the next page".into()));
    let third = window.press("C-h C-n").await;
    assert_ne!((&first, &second), (&second, &third));
    assert_eq!(window.note(), "3 of 3, C-h n shows the first page");
    assert_eq!(window.press("C-h n").await, first);
    assert_eq!(window.press("C-h p").await, third);
    assert_eq!(window.press("C-h C-p").await, second);
    // The sequence is still pending.
    assert_eq!(window.session.editor.pending(), "C-x");
    assert_eq!(window.press("v").await, ["a  git-stage    c  git-commit"]);
    window.press("C-g").await;
    assert_eq!(window.open("C-x").await, first);
}

#[tokio::test(start_paused = true)]
async fn the_list_can_have_the_descriptions() {
    let mut window = Window::new(24, 80);
    window.open("C-x v").await;
    let help =
        ["a  git-stage   Stages the saved file.", "c  git-commit  Commits the staged changes."];
    assert_eq!(window.press("C-h d").await, help);
    window.press("C-g").await;
    assert_eq!(window.open("C-x v").await, help, "the choice stays");
    assert_eq!(window.press("C-h C-d").await, ["a  git-stage    c  git-commit"]);
}
