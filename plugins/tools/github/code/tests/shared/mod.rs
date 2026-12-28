//! A window, and a made-up GitHub that answers the requests of the plugin.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};
use text_editor_interface::clock::Clock;
use text_editor_interface::{
    Answer, Call, ConnectionId, Form, FromPlugin, Outcome, Piece, Place, Problem, Project,
    QuestionId, ServiceEvent, ToPlugin, Tone, View, ViewId,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::timeout;

/// 2026-12-26 12:00:00 UTC.
pub const NOW: i64 = 1_798_286_400;
pub const LIST: ViewId = ViewId(1);
pub const RUN: ViewId = ViewId(2);
pub const TEXT: ViewId = ViewId(3);
pub const DRAFT: ViewId = ViewId(4);

/// A response of the server.
#[derive(Clone, Debug)]
pub struct Reply {
    pub code: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

pub fn ok(body: &Value) -> Reply {
    Reply { code: 200, headers: Vec::new(), body: body.to_string() }
}

pub fn text(body: &str) -> Reply {
    Reply { code: 200, headers: Vec::new(), body: body.into() }
}

pub fn refused(code: u16, message: &str) -> Reply {
    Reply { code, ..ok(&json!({ "message": message })) }
}

impl Reply {
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

/// A request that has arrived at the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The method, the server unless it is the API, the path and the query.
    pub line: String,
    pub token: Option<String>,
    pub body: String,
}

/// The files, the keyring and the servers around the plugin.
#[derive(Debug, Default)]
pub struct World {
    /// The replies for each request line. The last one stays.
    pub replies: RefCell<HashMap<String, Vec<Reply>>>,
    pub requests: RefCell<Vec<Request>>,
    pub files: RefCell<BTreeMap<String, String>>,
    pub stored: RefCell<BTreeMap<String, Vec<u8>>>,
    pub token: RefCell<Option<String>>,
    /// Whether the servers do not respond.
    pub is_silent: Cell<bool>,
    /// The connections of the requests without a response.
    silent: RefCell<Vec<(ConnectionId, Request)>>,
}

impl World {
    /// Returns a world with a project of `ada/tool` in `/p`.
    pub fn new() -> Self {
        let world = Self::default();
        let config = "[remote \"origin\"]\n\turl = git@github.com:ada/tool.git\n";
        world.file("/p/.git/config", config);
        world.file("/p/.git/HEAD", "ref: refs/heads/fix/font\n");
        world
    }

    pub fn file(&self, path: &str, content: &str) {
        self.files.borrow_mut().insert(path.into(), content.into());
    }

    pub fn signed_in(self) -> Self {
        self.token.replace(Some("secret".into()));
        self
    }

    /// Adds the reply for a request line such as `GET /user`.
    pub fn on(&self, line: &str, reply: Reply) {
        self.replies.borrow_mut().entry(line.into()).or_default().push(reply);
    }

    /// Returns the request lines since the last call.
    pub fn lines(&self) -> Vec<String> {
        self.requests.take().into_iter().map(|request| request.line).collect()
    }

    fn reply(&self, request: &Request) -> Reply {
        let mut replies = self.replies.borrow_mut();
        let Some(own) = replies.get_mut(&request.line) else {
            panic!("no reply for {}", request.line);
        };
        if own.len() > 1 { own.remove(0) } else { own[0].clone() }
    }

    fn answer(
        &self,
        call: Call,
        hosts: &mut Hosts,
        plugin: &UnboundedSender<ToPlugin>,
    ) -> Result<Outcome, Problem> {
        match call {
            Call::ReadFile { path } => {
                let files = self.files.borrow();
                let missing = || Problem::Failed("The file does not exist".into());
                files
                    .get(&path)
                    .map(|text| Outcome::Content(text.clone().into()))
                    .ok_or_else(missing)
            }
            Call::Load { name } => Ok(Outcome::Loaded(self.stored.borrow().get(&name).cloned())),
            Call::Save { name, content } => {
                self.stored.borrow_mut().insert(name, content);
                Ok(Outcome::Done)
            }
            Call::LoadSecret { .. } => {
                Ok(Outcome::Secret(self.token.borrow().clone().map(String::into_bytes)))
            }
            Call::SaveSecret { value, .. } => {
                self.token.replace(Some(String::from_utf8(value).unwrap()));
                Ok(Outcome::Done)
            }
            Call::DeleteSecret { .. } => {
                self.token.replace(None);
                Ok(Outcome::Done)
            }
            Call::Connect { connection, host, port, .. } => {
                assert_eq!(port, 443);
                hosts.insert(connection, (host, Vec::new()));
                Ok(Outcome::Done)
            }
            Call::Send { connection, data } => {
                let (host, bytes) = hosts.get_mut(&connection).unwrap();
                bytes.extend(data);
                if let Some(request) = parse(host, bytes) {
                    self.requests.borrow_mut().push(request.clone());
                    if self.is_silent.get() {
                        self.silent.borrow_mut().push((connection, request));
                    } else {
                        let data = write(&self.reply(&request));
                        let event = ServiceEvent::Received { connection, data };
                        let _ = plugin.send(ToPlugin::Service(event));
                    }
                }
                Ok(Outcome::Done)
            }
            Call::Disconnect { connection } => {
                hosts.remove(&connection);
                Ok(Outcome::Done)
            }
            call => panic!("{call:?}"),
        }
    }
}

type Hosts = HashMap<ConnectionId, (String, Vec<u8>)>;

/// Returns the request if all of its bytes are there.
fn parse(host: &str, bytes: &[u8]) -> Option<Request> {
    let text = std::str::from_utf8(bytes).unwrap();
    let (head, body) = text.split_once("\r\n\r\n")?;
    let mut lines = head.lines();
    let first = lines.next().unwrap().strip_suffix(" HTTP/1.1").unwrap();
    let headers: HashMap<_, _> = lines.filter_map(|line| line.split_once(": ")).collect();
    let length = headers.get("Content-Length").map_or(0, |text| text.parse().unwrap());
    if body.len() < length {
        return None;
    }
    let line = match host {
        "api.github.com" => first.into(),
        host => first.replacen(' ', &format!(" {host}"), 1),
    };
    let token = headers.get("Authorization").map(|text| (*text).to_owned());
    Some(Request { line, token, body: body.into() })
}

fn write(reply: &Reply) -> Vec<u8> {
    let mut text = format!("HTTP/1.1 {} x\r\nContent-Length: {}\r\n", reply.code, reply.body.len());
    for (name, value) in &reply.headers {
        text.extend([name, ": ", value, "\r\n"]);
    }
    (text + "\r\n" + &reply.body).into()
}

/// A window that keeps the views of the plugin.
pub struct Window {
    plugin: UnboundedSender<ToPlugin>,
    heard: UnboundedReceiver<FromPlugin>,
    pub views: BTreeMap<ViewId, View>,
    pub shown: Option<ViewId>,
    /// The line where the plugin has put the cursor.
    pub cursor: u32,
    /// The texts of the inputs.
    pub inputs: HashMap<ViewId, String>,
    pub count: u32,
    question: Cell<QuestionId>,
    pub unfinished: Option<String>,
}

impl Window {
    pub fn tell(&self, message: ToPlugin) {
        self.plugin.send(message).unwrap();
    }

    /// Sends the responses that the servers have kept back.
    pub fn respond(&self, world: &World) {
        world.is_silent.set(false);
        for (connection, request) in world.silent.take() {
            let data = write(&world.reply(&request));
            self.tell(ToPlugin::Service(ServiceEvent::Received { connection, data }));
        }
    }

    /// Runs a command for a file of a project.
    pub fn start(&self, command: &str, path: &str) {
        let project = Project { folder: "/p".into(), path: path.into(), environment: None };
        self.tell(ToPlugin::RunIn { command: command.into(), project });
    }

    /// Runs a command without a view or a project.
    pub fn run(&self, command: &str) {
        self.tell(ToPlugin::Run { command: command.into(), place: None });
    }

    /// Runs a command in the visible view. The cursor is at the first line with a text.
    pub fn at(&self, command: &str, text: &str) {
        let view = self.shown.unwrap();
        let line = self.lines().iter().position(|line| line.contains(text)).unwrap();
        let item = self.views[&view].lines[line].item;
        let place = Place {
            view,
            line: u32::try_from(line).unwrap(),
            item,
            input: self.inputs.get(&view).cloned(),
            cursor: None,
        };
        self.tell(ToPlugin::Run { command: command.into(), place: Some(place) });
    }

    /// Returns the next message that does not change a view. The test fails after a day without one.
    pub async fn next(&mut self) -> FromPlugin {
        loop {
            match timeout(Duration::from_hours(24), self.heard.recv()).await.unwrap().unwrap() {
                FromPlugin::Open(view) => {
                    if view.input.is_some() {
                        self.inputs.entry(view.id).or_default();
                    }
                    self.views.insert(view.id, view);
                }
                FromPlugin::Change { view, first, end, lines } => {
                    let view = self.views.get_mut(&view).unwrap();
                    view.lines.splice(first as usize..end as usize, lines);
                }
                FromPlugin::Status { view, status, is_unfinished } => {
                    let view = self.views.get_mut(&view).unwrap();
                    (view.status, view.is_unfinished) = (status, is_unfinished);
                }
                FromPlugin::Show { view } => self.shown = Some(view),
                FromPlugin::Go { line, .. } => self.cursor = line,
                FromPlugin::Edit { view, old, new, .. } => {
                    let input = self.inputs.get_mut(&view).unwrap();
                    if let Some(rest) = input.strip_prefix(&old) {
                        *input = new + rest;
                    }
                }
                FromPlugin::Close { view } => {
                    self.views.remove(&view).unwrap();
                    self.inputs.remove(&view);
                    self.shown = self.shown.filter(|shown| *shown != view);
                    self.tell(ToPlugin::Closed { view });
                }
                FromPlugin::Count(count) => self.count = count,
                FromPlugin::Unfinished(reason) => self.unfinished = reason,
                message => return message,
            }
        }
    }

    /// Waits until the plugin has nothing more to do for a second. This is less than its patience.
    pub async fn settle(&mut self) {
        let silent = timeout(Duration::from_millis(900), self.next()).await;
        assert!(silent.is_err(), "{silent:?}");
    }

    pub async fn said(&mut self) -> String {
        match self.next().await {
            FromPlugin::Say(text) => text,
            message => panic!("{message:?}"),
        }
    }

    pub async fn browsed(&mut self) -> String {
        match self.next().await {
            FromPlugin::Browse(url) => url,
            message => panic!("{message:?}"),
        }
    }

    /// Answers the next question, and returns its label and form.
    pub async fn answer(&mut self, answer: Option<Answer>) -> (String, Form) {
        match self.next().await {
            FromPlugin::Ask { question, label, form } => {
                self.question.set(question);
                self.tell(ToPlugin::Answered { question, answer });
                (label, form)
            }
            message => panic!("{message:?}"),
        }
    }

    pub async fn typed(&mut self, text: &str) -> (String, Form) {
        self.answer(Some(Answer::Text(text.into()))).await
    }

    /// Returns the texts of the visible view, with a bar between the pieces.
    pub fn lines(&self) -> Vec<String> {
        let view = &self.views[&self.shown.unwrap()];
        let text = |piece: &Piece| piece.text.clone();
        let line = |line: &text_editor_interface::Line| {
            line.pieces.iter().map(text).collect::<Vec<_>>().join(" | ")
        };
        view.lines.iter().map(line).collect()
    }

    /// Returns the lines of the visible view after the first empty one, which ends the keys.
    pub fn content(&self) -> Vec<String> {
        let lines = self.lines();
        let end = lines.iter().position(String::is_empty).unwrap();
        lines[end + 1..].to_vec()
    }

    pub fn status(&self) -> &str {
        &self.views[&self.shown.unwrap()].status
    }

    /// Returns the tone of the first piece with a text.
    pub fn tone(&self, text: &str) -> Tone {
        let lines = &self.views[&self.shown.unwrap()].lines;
        let mut pieces = lines.iter().flat_map(|line| &line.pieces);
        pieces.find(|piece| piece.text.contains(text)).unwrap().tone
    }

    /// Reports that the window shows a view.
    pub fn look(&self, view: ViewId) {
        self.tell(ToPlugin::Shown { view, first: 0, end: 50, is_read: true, changes: 0 });
    }

    /// Attaches the plugin to a new window, which has none of the views.
    pub fn attach(&mut self, width: u16) {
        self.views.clear();
        self.tell(ToPlugin::Attached { zone: "UTC".into(), width });
    }
}

/// Runs the plugin with a window until the end of a test. The time in the plugin follows the clock of
/// the test.
pub async fn with(world: &World, test: impl AsyncFnOnce(&mut Window)) {
    let (plugin, messages) = unbounded_channel();
    let (editor, mut calls) = unbounded_channel();
    let (other, heard) = unbounded_channel();
    let mut window = Window {
        plugin: plugin.clone(),
        heard,
        views: BTreeMap::new(),
        shown: None,
        cursor: 0,
        inputs: HashMap::new(),
        count: 0,
        question: Cell::new(QuestionId(0)),
        unfinished: None,
    };
    window.attach(100);
    let start = Rc::new(tokio::time::Instant::now());
    let clock = Clock::new(move || NOW + i64::try_from(start.elapsed().as_secs()).unwrap());
    let host = async {
        let mut hosts = Hosts::new();
        while let Some(message) = calls.recv().await {
            let FromPlugin::Call { request, call } = message else {
                let _ = other.send(message);
                continue;
            };
            let result = world.answer(call, &mut hosts, &plugin);
            let _ = plugin.send(ToPlugin::Replied { request, result });
        }
    };
    tokio::select! {
        () = wasm_plugin_github::run(clock, messages, editor) => panic!("the plugin has ended"),
        () = host => panic!("the host has ended"),
        () = test(&mut window) => {}
    }
}
