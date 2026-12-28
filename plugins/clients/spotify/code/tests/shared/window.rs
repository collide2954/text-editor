//! An editor for the tests, which forwards the connections of the plugin to the made-up Spotify.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::mem::replace;
use std::time::Duration;

use text_editor_interface::text::length;
use text_editor_interface::{
    Answer, Call, Choice, ConnectionId, Form, FromPlugin, Outcome, PictureId, Place, Problem,
    QuestionId, ServiceEvent, ToPlugin, View, ViewId, skeleton,
};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, timeout_at};
use wasm_plugin_spotify::{Servers, run};

use super::server::{CLIENT, Server};

pub const NOW: ViewId = ViewId(1);
pub const LIST: ViewId = ViewId(2);
pub const SETUP: ViewId = ViewId(3);
const LOGO: PictureId = PictureId(0);
/// The number of lines in the window.
const HEIGHT: u32 = 40;
const WIDTH: u16 = 80;

pub struct Window {
    plugin: UnboundedSender<ToPlugin>,
    heard: UnboundedReceiver<FromPlugin>,
    pub server: Server,
    /// The reason why a connection fails.
    pub offline: Option<String>,
    pub files: BTreeMap<String, Vec<u8>>,
    pub keyring: BTreeMap<String, String>,
    /// Whether the keyring stores nothing.
    pub is_locked: bool,
    /// The data of each open connection.
    connections: HashMap<ConnectionId, Vec<u8>>,
    /// Whether the server leaves the requests without an answer.
    pub is_silent: bool,
    pub views: BTreeMap<ViewId, View>,
    changes: HashMap<ViewId, u32>,
    pub shown: Option<ViewId>,
    pub line: u32,
    /// The questions that are open.
    pub questions: VecDeque<(QuestionId, String, Form)>,
    /// The rows of the last search.
    pub found: Vec<Choice>,
    pub problem: String,
    pub said: Vec<String>,
    pub pages: Vec<String>,
    /// The number of pictures that the editor has, without the logo.
    pub pictures: usize,
    pub has_logo: bool,
}

/// Runs the plugin with an account that is signed in.
pub async fn with_account(test: impl AsyncFnOnce(&mut Window)) {
    with(async |window| {
        window.files.insert("client-id".into(), CLIENT.into());
        let key = window.server.signed_in();
        window.keyring.insert("refresh-token".into(), key);
        test(window).await;
    })
    .await;
}

/// Runs the plugin until the end of a test.
pub async fn with(test: impl AsyncFnOnce(&mut Window)) {
    let (plugin, messages) = unbounded_channel();
    let (editor, heard) = unbounded_channel();
    let mut window = Window {
        plugin,
        heard,
        server: Server::new(),
        offline: None,
        files: BTreeMap::new(),
        keyring: BTreeMap::new(),
        is_locked: false,
        connections: HashMap::new(),
        is_silent: false,
        views: BTreeMap::new(),
        changes: HashMap::new(),
        shown: None,
        line: 0,
        questions: VecDeque::new(),
        found: Vec::new(),
        problem: String::new(),
        said: Vec::new(),
        pages: Vec::new(),
        pictures: 0,
        has_logo: false,
    };
    window.tell(ToPlugin::Attached { zone: "UTC".into(), width: WIDTH });
    // The pictures come from the same server as the answers.
    let servers = Servers::new("http://127.0.0.1", "http://127.0.0.1/v1").unwrap();
    select! {
        () = run(servers, messages, editor) => panic!("the plugin has ended"),
        () = test(&mut window) => {}
    }
}

impl Window {
    pub fn tell(&self, message: ToPlugin) {
        self.plugin.send(message).unwrap();
    }

    /// Runs a command at the cursor, or without a view.
    pub fn run(&self, command: &str) {
        let place = self.shown.map(|view| Place {
            view,
            line: self.line,
            item: self.views[&view].lines.get(self.line as usize).and_then(|line| line.item),
            input: None,
            cursor: None,
        });
        self.tell(ToPlugin::Run { command: command.into(), place });
    }

    /// Runs a command, and lets a moment pass.
    pub async fn press(&mut self, command: &str) {
        self.run(command);
        self.pass(100).await;
    }

    /// Handles the messages of the plugin for a time in milliseconds.
    pub async fn pass(&mut self, millis: u64) {
        let end = Instant::now() + Duration::from_millis(millis);
        while let Ok(message) = timeout_at(end, self.heard.recv()).await {
            self.hear(message.unwrap());
        }
    }

    /// Handles the messages of the plugin until something is the case.
    pub async fn until(&mut self, what: &str, is_done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !is_done(self) {
            let message = timeout_at(end, self.heard.recv()).await;
            let message = message.unwrap_or_else(|_| panic!("not {what}: {:#?}", self.lines()));
            self.hear(message.unwrap());
        }
    }

    fn hear(&mut self, message: FromPlugin) {
        match message {
            FromPlugin::Open(view) => {
                // Everything from Spotify is below the logo, which is there from the start.
                let logo: Vec<_> = view.lines.iter().filter_map(|line| line.strip).collect();
                let logo = logo.iter().take(3).map(|strip| (strip.picture, strip.row));
                let is_first = logo.eq([(LOGO, 0), (LOGO, 1), (LOGO, 2)]) && self.has_logo;
                assert_eq!(is_first, view.id != SETUP, "{view:?}");
                self.changes.insert(view.id, 0);
                self.views.insert(view.id, view);
            }
            FromPlugin::Change { view: id, first, end, lines } => {
                let view = self.views.get_mut(&id).unwrap();
                view.lines.splice(first as usize..end as usize, lines);
                *self.changes.get_mut(&id).unwrap() += 1;
                if self.shown == Some(id) {
                    self.look();
                }
            }
            FromPlugin::Status { view, status, .. } => {
                self.views.get_mut(&view).unwrap().status = status;
            }
            FromPlugin::Show { view } => self.show(view),
            FromPlugin::Go { line, .. } => self.line = line,
            FromPlugin::Close { view } => self.close(view),
            FromPlugin::Say(text) => self.said.push(text),
            FromPlugin::Ask { question, label, form } => {
                self.questions.push_back((question, label, form));
            }
            FromPlugin::Withdraw { question } => {
                self.questions.retain(|(own, ..)| *own != question);
            }
            FromPlugin::Found { choices, problem, .. } => {
                (self.found, self.problem) = (choices, problem);
            }
            FromPlugin::Browse(page) => self.pages.push(page),
            FromPlugin::Picture { picture, width, height, pixels } => {
                assert_eq!(pixels.len(), (width * height * 4) as usize);
                if picture == LOGO {
                    assert!(!replace(&mut self.has_logo, true));
                } else {
                    self.pictures += 1;
                }
            }
            FromPlugin::Forget { .. } => self.pictures -= 1,
            FromPlugin::Call { request, call } => {
                let result = self.serve(call);
                self.tell(ToPlugin::Replied { request, result });
                self.respond();
            }
            message => panic!("{message:?}"),
        }
    }

    /// Reports the visible lines.
    fn look(&self) {
        let Some(view) = self.shown else { return };
        let end = u32::try_from(self.views[&view].lines.len()).unwrap();
        let first = self.line.saturating_sub(HEIGHT / 2);
        let (end, changes) = (end.min(first + HEIGHT), self.changes[&view]);
        self.tell(ToPlugin::Shown { view, first, end, is_read: true, changes });
    }

    pub fn show(&mut self, view: ViewId) {
        self.hide();
        self.shown = Some(view);
        self.look();
    }

    /// Shows a file in place of the view.
    pub fn hide(&mut self) {
        if let Some(view) = self.shown.take() {
            let changes = self.changes[&view];
            self.tell(ToPlugin::Shown { view, first: 0, end: 0, is_read: false, changes });
        }
    }

    pub fn close(&mut self, view: ViewId) {
        if self.shown == Some(view) {
            self.hide();
        }
        self.views.remove(&view);
        self.tell(ToPlugin::Closed { view });
    }

    /// Moves the cursor to the line with a text.
    pub fn go(&mut self, text: &str) {
        let lines = self.lines();
        let line = lines.iter().rposition(|line| line.contains(text));
        self.line = u32::try_from(line.unwrap_or_else(|| panic!("{lines:#?}"))).unwrap();
        self.look();
    }

    fn serve(&mut self, call: Call) -> Result<Outcome, Problem> {
        let text = |bytes| String::from_utf8(bytes).unwrap();
        Ok(match call {
            Call::Connect { connection, .. } => {
                if let Some(reason) = &self.offline {
                    return Err(Problem::Failed(reason.clone()));
                }
                self.connections.insert(connection, Vec::new());
                Outcome::Done
            }
            Call::Send { connection, data } => {
                self.connections.get_mut(&connection).unwrap().extend(data);
                Outcome::Done
            }
            Call::Disconnect { connection } => {
                self.connections.remove(&connection);
                Outcome::Done
            }
            Call::Load { name } => Outcome::Loaded(self.files.get(&name).cloned()),
            Call::Save { name, content } => {
                self.files.insert(name, content);
                Outcome::Done
            }
            Call::LoadSecret { name } => {
                Outcome::Secret(self.keyring.get(&name).map(|own| own.clone().into_bytes()))
            }
            Call::SaveSecret { .. } if self.is_locked => {
                return Err(Problem::Failed("The keyring is locked".into()));
            }
            Call::SaveSecret { name, value } => {
                self.keyring.insert(name, text(value));
                Outcome::Done
            }
            Call::DeleteSecret { name } => {
                self.keyring.remove(&name);
                Outcome::Done
            }
            call => panic!("{call:?}"),
        })
    }

    /// Sends the responses to all complete requests.
    pub fn respond(&mut self) {
        if self.is_silent {
            return;
        }
        for (connection, request) in &mut self.connections {
            let Some(data) = self.server.respond(request) else { continue };
            request.clear();
            let connection = *connection;
            for event in [
                ServiceEvent::Received { connection, data },
                ServiceEvent::Disconnected { connection, reason: None },
            ] {
                self.plugin.send(ToPlugin::Service(event)).unwrap();
            }
        }
    }

    /// Returns the label and the rows of the question that is open.
    pub fn question(&self) -> (&str, Vec<String>) {
        let (_, label, form) = self.questions.front().unwrap();
        let Form::Choice { choices } = form else { return (label, Vec::new()) };
        (label, choices.iter().map(row).collect())
    }

    pub fn answer(&mut self, answer: Option<Answer>) {
        let (question, ..) = self.questions.pop_front().unwrap();
        self.tell(ToPlugin::Answered { question, answer });
    }

    pub async fn choose(&mut self, name: &str) {
        self.answer(Some(Answer::Text(name.into())));
        self.pass(100).await;
    }

    pub fn write(&self, text: &str) {
        let (question, ..) = self.questions.front().unwrap();
        self.tell(ToPlugin::Typed { question: *question, text: text.into() });
    }

    pub fn found(&self) -> Vec<String> {
        self.found.iter().map(row).collect()
    }

    /// Returns the lines of the visible view.
    pub fn lines(&self) -> Vec<String> {
        let Some(view) = self.shown else { return Vec::new() };
        let text = |line: &text_editor_interface::Line| {
            line.pieces.iter().fold(String::new(), |text, piece| {
                let space = usize::from(piece.cell).checked_sub(length(&text));
                text + &" ".repeat(space.unwrap()) + &piece.text
            })
        };
        self.views[&view].lines.iter().map(text).collect()
    }

    /// Whether a line contains this text.
    pub fn has(&self, text: &str) -> bool {
        self.lines().iter().any(|line| line.contains(text))
    }

    /// Whether a view has gray bars in place of content that is still loading.
    pub fn has_bars(&self, view: ViewId) -> bool {
        self.views[&view].lines.iter().any(skeleton::is_pending)
    }

    /// Returns the requests since the last call.
    pub fn requests(&mut self) -> Vec<String> {
        std::mem::take(&mut self.server.requests)
    }

    pub fn last_said(&self) -> &str {
        self.said.last().map_or("", String::as_str)
    }
}

fn row(choice: &Choice) -> String {
    let columns = [&choice.name, &choice.detail, &choice.help];
    let columns: Vec<_> = columns.into_iter().filter(|text| !text.is_empty()).cloned().collect();
    columns.join(" | ")
}
