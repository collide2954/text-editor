//! An editor and a host for the tests of the plugin. The test is the server.

use std::collections::BTreeMap;
use std::time::Duration;

use text_editor_interface::{
    Answer, Block, Button, Call, ConnectionId, Document, DocumentEvent, DocumentId, DocumentPlace,
    Form, FromPlugin, Line, Outcome, Place, Problem, Project, QuestionId, Security, ServiceEvent,
    TextEdit, ToPlugin, View, ViewId, encode,
};
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::timeout;
use wasm_plugin_http::run;

pub const FILE: DocumentId = DocumentId(1);
pub const PANE: ViewId = ViewId(1);

/// A connection of the plugin to a server.
#[derive(Debug)]
pub struct Connection {
    pub id: ConnectionId,
    /// The address, such as `http://localhost:80`.
    pub address: String,
    pub sent: Vec<u8>,
    pub is_open: bool,
}

pub struct Editor {
    plugin: UnboundedSender<ToPlugin>,
    heard: UnboundedReceiver<FromPlugin>,
    text: String,
    pub blocks: Vec<Block>,
    pub buttons: Vec<Button>,
    /// The text in the mode line of the file.
    pub state: String,
    pub pane: Option<View>,
    /// The open question.
    pub question: Option<(QuestionId, String, Form)>,
    pub said: Vec<String>,
    pub connections: Vec<Connection>,
    /// The secrets in the keyring, or `None` for a system without one.
    pub keyring: Option<BTreeMap<String, String>>,
    pub files: BTreeMap<String, String>,
    /// The reason for which the next connections fail.
    pub refusal: Option<String>,
    /// All messages of the plugin for the window, as bytes.
    pub window: Vec<u8>,
}

/// Runs the plugin with an open file until the end of a test.
pub async fn with(requests: &str, test: impl AsyncFnOnce(&mut Editor)) {
    let (plugin, messages) = unbounded_channel();
    let (editor, heard) = unbounded_channel();
    let mut own = Editor {
        plugin,
        heard,
        text: requests.into(),
        blocks: Vec::new(),
        buttons: Vec::new(),
        state: String::new(),
        pane: None,
        question: None,
        said: Vec::new(),
        connections: Vec::new(),
        keyring: Some(BTreeMap::new()),
        files: BTreeMap::new(),
        refusal: None,
        window: Vec::new(),
    };
    let all = async {
        own.attach().await;
        test(&mut own).await;
    };
    select! {
        () = run(messages, editor) => panic!("the plugin has ended"),
        () = all => {}
    }
}

impl Editor {
    pub fn tell(&self, message: ToPlugin) {
        self.plugin.send(message).unwrap();
    }

    /// Connects a new window with the file.
    pub async fn attach(&mut self) {
        self.tell(ToPlugin::Attached { zone: "UTC".into(), width: 40 });
        self.open("/p/a.http").await;
    }

    pub async fn open(&mut self, path: &str) {
        let (text, is_saved) = (self.text.clone(), true);
        let document = Document { id: FILE, path: path.into(), text, is_saved };
        self.blocks.clear();
        self.buttons.clear();
        self.tell(ToPlugin::Document(DocumentEvent::Opened(document)));
        self.tell(ToPlugin::Document(DocumentEvent::Shown { document: Some(FILE), width: 60 }));
        self.settle().await;
    }

    /// Replaces the only place with the text `old`.
    pub async fn edit(&mut self, old: &str, new: &str) {
        let at = self.text.find(old).unwrap();
        let start = self.text[..at].chars().count() as u32;
        let edit = TextEdit { start, end: start + old.chars().count() as u32, text: new.into() };
        self.text = self.text.replacen(old, new, 1);
        let edits = vec![edit];
        self.tell(ToPlugin::Document(DocumentEvent::Changed { document: FILE, edits }));
        self.settle().await;
    }

    /// Runs a command at the first place with a text.
    pub async fn run(&mut self, command: &str, place: &str) {
        let at = self.text.find(place).unwrap();
        let position = self.text[..at].chars().count() as u32;
        let folder = "/p".to_owned();
        let project = Project { path: format!("{folder}/a.http"), folder, environment: None };
        self.tell(ToPlugin::RunAt {
            command: command.into(),
            place: DocumentPlace { document: FILE, position },
            project: (command == "http-send").then_some(project),
        });
        self.settle().await;
    }

    pub async fn run_in_pane(&mut self, command: &str) {
        let place = Place { view: PANE, line: 0, item: None, input: None, cursor: None };
        self.tell(ToPlugin::Run { command: command.into(), place: Some(place) });
        self.settle().await;
    }

    /// Returns the label of the open question.
    pub fn asked(&self) -> &str {
        self.question.as_ref().map_or("", |(_, label, _)| label)
    }

    pub async fn answer(&mut self, answer: Option<Answer>) {
        let (question, _, form) = self.question.take().unwrap();
        match (&form, &answer) {
            (Form::Hidden, Some(Answer::Hidden(_)))
            | (Form::Confirmation, Some(Answer::Confirmed(_)))
            | (Form::Text { .. }, Some(Answer::Text(_)))
            | (_, None) => {}
            _ => panic!("{form:?} {answer:?}"),
        }
        self.tell(ToPlugin::Answered { question, answer });
        self.settle().await;
    }

    pub async fn write(&mut self, text: &str) {
        self.answer(Some(Answer::Text(text.into()))).await;
    }

    pub async fn write_hidden(&mut self, text: &str) {
        self.answer(Some(Answer::Hidden(text.into()))).await;
    }

    pub async fn confirm(&mut self, is_yes: bool) {
        self.answer(Some(Answer::Confirmed(is_yes))).await;
    }

    /// Sends data from the server on the last connection.
    pub async fn receive(&mut self, data: impl AsRef<[u8]>) {
        let id = self.connections.last().unwrap().id;
        self.receive_on(id, data).await;
    }

    pub async fn receive_on(&mut self, connection: ConnectionId, data: impl AsRef<[u8]>) {
        let event = ServiceEvent::Received { connection, data: data.as_ref().to_vec() };
        self.tell(ToPlugin::Service(event));
        self.settle().await;
    }

    /// Ends the last connection on the side of the server.
    pub async fn hang_up(&mut self) {
        let connection = self.connections.last().unwrap().id;
        self.tell(ToPlugin::Service(ServiceEvent::Disconnected { connection, reason: None }));
        self.settle().await;
    }

    /// Returns the last request of the plugin as text.
    pub fn sent(&self) -> String {
        String::from_utf8(self.connections.last().unwrap().sent.clone()).unwrap()
    }

    /// Returns the texts of a block, without the ones of a folded block.
    pub fn block(&self, index: usize) -> Vec<String> {
        self.blocks[index].lines.as_deref().unwrap().iter().map(text).collect()
    }

    /// Returns the texts of the pane.
    pub fn page(&self) -> Vec<String> {
        self.pane.as_ref().unwrap().lines.iter().map(text).collect()
    }

    pub fn labels(&self) -> Vec<&str> {
        self.buttons.iter().map(|button| button.label.as_str()).collect()
    }

    /// Handles the messages of the plugin until it waits.
    pub async fn settle(&mut self) {
        while let Ok(message) = timeout(Duration::from_millis(1), self.heard.recv()).await {
            let message = message.unwrap();
            if let FromPlugin::Call { request, call } = message {
                if let Some(result) = self.reply(call) {
                    self.tell(ToPlugin::Replied { request, result });
                }
                continue;
            }
            self.window.extend(encode(&message).unwrap());
            self.hear(message);
        }
    }

    fn hear(&mut self, message: FromPlugin) {
        match message {
            FromPlugin::Blocks { document: FILE, mut blocks, .. } => {
                for block in &mut blocks {
                    let mut old = self.blocks.iter().filter(|old| old.id == block.id);
                    let known = old.next().and_then(|old| old.lines.clone());
                    block.lines = block.lines.take().or(known);
                    assert!(block.lines.is_some());
                }
                self.blocks = blocks;
            }
            FromPlugin::Buttons { document: FILE, buttons, .. } => self.buttons = buttons,
            FromPlugin::DocumentStatus { document: FILE, state, .. } => self.state = state,
            FromPlugin::OpenBelow(view) => self.pane = Some(view),
            FromPlugin::Change { view: PANE, first, end, lines } => {
                let pane = self.pane.as_mut().unwrap();
                pane.lines.splice(first as usize..end as usize, lines);
            }
            FromPlugin::Close { view: PANE } => self.pane = None,
            FromPlugin::Show { view: PANE }
            | FromPlugin::Point { view: PANE, .. }
            | FromPlugin::Reveal { document: FILE, .. } => {}
            FromPlugin::Ask { question, label, form } => {
                assert!(self.question.is_none(), "{label}");
                self.question = Some((question, label, form));
            }
            FromPlugin::Withdraw { question } => {
                self.question.take_if(|(own, ..)| *own == question);
            }
            FromPlugin::Say(text) => self.said.push(text),
            message => panic!("{message:?}"),
        }
    }

    fn reply(&mut self, call: Call) -> Option<Result<Outcome, Problem>> {
        let failed = |reason: &str| Err(Problem::Failed(reason.into()));
        Some(match call {
            Call::Connect { connection: id, host, port, security } => {
                let scheme = if security == Security::Plain { "http" } else { "https" };
                let address = format!("{scheme}://{host}:{port}");
                let is_open = self.refusal.is_none();
                self.connections.push(Connection { id, address, sent: Vec::new(), is_open });
                match self.refusal.take() {
                    Some(reason) if reason.is_empty() => return None,
                    Some(reason) => failed(&reason),
                    None => Ok(Outcome::Done),
                }
            }
            Call::Send { connection, data } => {
                let own = self.connections.iter_mut().find(|own| own.id == connection);
                own.unwrap().sent.extend(data);
                Ok(Outcome::Done)
            }
            Call::Disconnect { connection } => {
                let own = self.connections.iter_mut().find(|own| own.id == connection);
                own.unwrap().is_open = false;
                Ok(Outcome::Done)
            }
            Call::ReadFile { path } => match self.files.get(&path) {
                Some(text) => Ok(Outcome::Content(text.clone().into())),
                None => failed(&format!("{path} does not exist")),
            },
            call => match (&mut self.keyring, call) {
                (Some(own), Call::LoadSecret { name }) => {
                    Ok(Outcome::Secret(own.get(&name).map(|value| value.clone().into())))
                }
                (Some(own), Call::SaveSecret { name, value }) => {
                    own.insert(name, String::from_utf8(value).unwrap());
                    Ok(Outcome::Done)
                }
                (Some(own), Call::DeleteSecret { name }) => {
                    own.remove(&name);
                    Ok(Outcome::Done)
                }
                (None, _) => failed("The system does not have a keyring"),
                (_, call) => panic!("{call:?}"),
            },
        })
    }
}

fn text(line: &Line) -> String {
    line.pieces.iter().fold(String::new(), |text, piece| {
        format!("{text:cell$}{}", piece.text, cell = usize::from(piece.cell))
    })
}
