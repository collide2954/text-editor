use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use text_editor_interface::clock::Clock;
use text_editor_interface::{
    Call, ConnectionId, FromPlugin, Outcome, Problem, RequestId, Security, ServiceEvent, ToPlugin,
    decode, encode,
};
use text_editor_protocol::{Answer, Call as HostCall, Event};
use text_editor_window::Row;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use wasm_plugin_irc::Plugin;

use crate::session::{Session, line};

/// Friday, 25 December 2026, 14:02 in UTC, in milliseconds.
pub const NOW: i64 = 1_798_207_320_000;
pub const NETWORK: &str = "\
# The network of the tests.
[[network]]
name = \"Example\"
host = \"irc.example.org\"
nick = \"ada\"
";

/// A connection to a fake server.
#[derive(Debug)]
pub struct Connection {
    pub id: ConnectionId,
    /// The address, such as `irc.example.org:6697`.
    pub address: String,
    pub security: Security,
    /// The lines that the test has not read yet.
    pub sent: Vec<String>,
}

/// An editor with 14 rows of 70 cells, the plugin and the fake host of both.
pub struct Irc {
    pub session: Session,
    pub plugin: Plugin,
    messages: UnboundedReceiver<FromPlugin>,
    pub now: Rc<Cell<i64>>,
    pub files: BTreeMap<String, String>,
    pub keyring: BTreeMap<String, String>,
    /// The reason for which the next connections fail.
    pub refusal: Option<Problem>,
    /// Whether the system accepts the data for a server.
    pub writes: bool,
    unwritten: VecDeque<RequestId>,
    pub open: Vec<Connection>,
    /// Everything that the plugin has said.
    pub said: Vec<String>,
    size: (usize, usize),
}

impl Irc {
    /// An editor with a file of the networks, and with the plugin that has not started.
    pub fn new(networks: &str) -> Self {
        let mut session = Session::with_plugin(include_str!("../../../plugin.toml"));
        let effects = session.editor.set_size(14, 70);
        session.take(effects);
        session.calls.clear();
        let now = Rc::new(Cell::new(NOW));
        let time = Rc::clone(&now);
        let (editor, messages) = unbounded_channel();
        let mut files = BTreeMap::new();
        if !networks.is_empty() {
            files.insert("networks.toml".into(), networks.into());
        }
        Self {
            session,
            plugin: Plugin::new(editor, Clock::with_milliseconds(move || time.get())),
            messages,
            now,
            files,
            keyring: BTreeMap::new(),
            refusal: None,
            writes: true,
            unwritten: VecDeque::new(),
            open: Vec::new(),
            said: Vec::new(),
            size: (14, 70),
        }
    }

    /// An editor with the list, and a server that has accepted the user `ada`.
    pub fn online(caps: &str) -> Self {
        let mut irc = Self::new(NETWORK);
        irc.press("M-x i r c RET");
        irc.register(caps);
        irc
    }

    /// Completes the registration of the last connection.
    pub fn register(&mut self, caps: &str) {
        self.server(&format!(":irc.example.org CAP * LS :{caps}"));
        if !caps.is_empty() {
            self.server(&format!(":irc.example.org CAP * ACK :{caps}"));
        }
        self.server(
            ":irc.example.org 001 ada :Welcome to Example
             :irc.example.org 422 ada :There is no message of the day",
        );
        self.sent();
    }

    /// Joins `#rust`, which Ben and Cara are in, and returns to the list.
    pub fn with_channel(caps: &str) -> Self {
        let mut irc = Self::online(caps);
        irc.press("j # r u s t RET");
        assert_eq!(irc.sent(), ["JOIN #rust"]);
        irc.joined("#rust");
        assert_eq!(irc.name(), "#rust");
        irc.press("C-x b * i r c * RET");
        irc
    }

    pub fn joined(&mut self, channel: &str) {
        self.server(&format!(
            ":ada!a@ada.example JOIN {channel}
             :irc.example.org 332 ada {channel} :The Rust language
             :irc.example.org 353 ada = {channel} :ada @ben +cara
             :irc.example.org 366 ada {channel} :End of the names"
        ));
        self.sent();
    }

    /// Presses the keys, and draws the window after each one.
    pub fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.session.press(key);
            self.draw();
        }
    }

    pub fn write(&mut self, text: &str) {
        self.session.write(text);
        self.draw();
    }

    /// Draws the window, and forwards all messages until there are no more.
    pub fn draw(&mut self) -> Vec<Row> {
        loop {
            let (rows, cells) = self.size;
            let rows = self.session.editor.screen(rows, cells).rows;
            let effects = self.session.editor.after_screen();
            self.session.take(effects);
            if !self.forward() {
                return rows;
            }
        }
    }

    /// Does the work of the host. Returns whether there was a message.
    fn forward(&mut self) -> bool {
        let calls = std::mem::take(&mut self.session.calls);
        let mut is_busy = !calls.is_empty();
        for request in calls {
            match request.call {
                HostCall::StartPlugin { width, .. } => {
                    self.session.reply(request.id, Ok(Answer::Done));
                    self.plugin.hear(ToPlugin::Attached { zone: "UTC".into(), width });
                }
                HostCall::ToPlugin { message, .. } => self.plugin.hear(decode(&message).unwrap()),
                _ => {}
            }
        }
        while let Ok(message) = self.messages.try_recv() {
            is_busy = true;
            match message {
                FromPlugin::Call { request, call } => self.serve(request, call),
                message => {
                    if let FromPlugin::Say(text) = &message {
                        self.said.push(text.clone());
                    }
                    let (plugin, message) = ("irc".into(), encode(&message).unwrap());
                    let effects = self.session.editor.hear(Event::FromPlugin { plugin, message });
                    self.session.take(effects);
                }
            }
        }
        is_busy
    }

    fn serve(&mut self, request: RequestId, call: Call) {
        let bytes = |text: &String| text.clone().into_bytes();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        let mut result = Ok(Outcome::Done);
        match call {
            Call::Connect { connection: id, host, port, security } => {
                let address = format!("{host}:{port}");
                match &self.refusal {
                    Some(problem) => result = Err(problem.clone()),
                    None => {
                        self.open.push(Connection { id, address, security, sent: Vec::new() });
                    }
                }
            }
            Call::Send { connection, data } => {
                match self.open.iter_mut().find(|open| open.id == connection) {
                    Some(open) => open.sent.push(text(data).trim_end().into()),
                    None => result = Err(Problem::Failed("The connection is not open".into())),
                }
                if !self.writes {
                    self.unwritten.push_back(request);
                    return;
                }
            }
            Call::Disconnect { connection } => self.open.retain(|open| open.id != connection),
            Call::Load { name } => result = Ok(Outcome::Loaded(self.files.get(&name).map(bytes))),
            Call::Save { name, content } => drop(self.files.insert(name, text(content))),
            Call::LoadSecret { name } => {
                result = Ok(Outcome::Secret(self.keyring.get(&name).map(bytes)));
            }
            Call::SaveSecret { name, value } => drop(self.keyring.insert(name, text(value))),
            Call::DeleteSecret { name } => drop(self.keyring.remove(&name)),
            other => panic!("{other:?}"),
        }
        self.plugin.hear(ToPlugin::Replied { request, result });
    }

    /// Reports to the plugin that the system has accepted all data.
    pub fn write_all(&mut self) {
        self.writes = true;
        for request in std::mem::take(&mut self.unwritten) {
            self.plugin.hear(ToPlugin::Replied { request, result: Ok(Outcome::Done) });
        }
        self.draw();
    }

    /// Sends lines from the server of the last connection.
    pub fn server(&mut self, lines: &str) {
        let id = self.open.last().unwrap().id;
        self.server_of(id, lines);
    }

    pub fn server_of(&mut self, connection: ConnectionId, lines: &str) {
        for line in lines.lines() {
            let data = format!("{}\r\n", line.trim_start()).into_bytes();
            self.plugin.hear(ToPlugin::Service(ServiceEvent::Received { connection, data }));
        }
        self.draw();
    }

    /// Sends a message from a person to `ada` or a channel.
    pub fn hear(&mut self, from: &str, target: &str, text: &str) {
        self.server(&format!(":{from}!{from}@{from}.example PRIVMSG {target} :{text}"));
    }

    /// Closes the last connection.
    pub fn lose(&mut self, reason: Option<&str>) {
        let connection = self.open.pop().unwrap().id;
        let reason = reason.map(str::to_owned);
        self.unwritten.clear();
        self.plugin.hear(ToPlugin::Service(ServiceEvent::Disconnected { connection, reason }));
        self.draw();
    }

    /// Returns the lines that the plugin has sent on the last connection since the last call.
    pub fn sent(&mut self) -> Vec<String> {
        std::mem::take(&mut self.open.last_mut().unwrap().sent)
    }

    /// Lets the time pass, with a tick whenever the plugin needs one.
    pub fn wait(&mut self, seconds: i64) {
        let end = self.now.get() + seconds * 1000;
        while let Some(delay) = self.plugin.delay()
            && let at = self.now.get() + i64::try_from(delay.as_millis()).unwrap()
            && at <= end
        {
            self.now.set(at);
            self.plugin.tick();
            self.draw();
        }
        self.now.set(end);
    }

    /// Returns the rows of the window. Those of the list are without the keys above it.
    pub fn rows(&mut self) -> Vec<Row> {
        let mut rows = self.draw();
        if rows.first().is_some_and(|row| line(row).starts_with("  RET  open")) {
            let end = rows.iter().position(|row| line(row).is_empty()).unwrap();
            rows.drain(..=end);
        }
        rows
    }

    pub fn lines(&mut self) -> Vec<String> {
        self.rows().iter().map(line).collect()
    }

    /// Returns the text of the minibuffer.
    pub fn bottom(&mut self) -> String {
        self.session.editor.screen(self.size.0, self.size.1).bottom
    }

    pub fn message(&self) -> &str {
        self.session.editor.message()
    }

    pub fn name(&self) -> &str {
        self.session.editor.name()
    }

    pub fn mode(&mut self) -> String {
        self.session.editor.screen(self.size.0, self.size.1).mode.to_string()
    }

    pub fn resize(&mut self, rows: usize, width: usize) {
        self.size = (rows, width);
        let effects = self.session.editor.set_size(rows, width);
        self.session.take(effects);
        self.draw();
    }
}
