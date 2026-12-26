use text_editor_interface::{ConnectionId, Secret};
use wasm_plugin_irc::{
    Change, Chat, ChatId, Client, Closed, Input, NetworkId, Output, Positions, SendId, Settings,
    State,
};

/// 25 December 2026, 14:02 in UTC.
pub const NOW: i64 = 1_798_207_320_000;
pub const SECOND: i64 = 1_000;

pub fn settings() -> Settings {
    Settings { has_password: false, ..Settings::new("Example", "irc.example.org", "ada") }
}

pub fn with_login() -> Settings {
    Settings { login: Some("ada".into()), has_password: true, ..settings() }
}

/// A client with a clock and the lines that it has sent.
pub struct World {
    pub client: Client,
    pub now: i64,
    /// The connections that are open, with the lines that the test has not read yet.
    pub open: Vec<(ConnectionId, Vec<String>)>,
    pub outputs: Vec<Output>,
    pub changes: Vec<Change>,
    /// Whether the host writes each line at once.
    pub writes: bool,
}

impl World {
    pub fn new(settings: Settings) -> Self {
        Self::with(vec![settings], Positions::new())
    }

    pub fn with(settings: Vec<Settings>, positions: Positions) -> Self {
        let mut world = Self {
            client: Client::new(settings, positions),
            now: NOW,
            open: Vec::new(),
            outputs: Vec::new(),
            changes: Vec::new(),
            writes: true,
        };
        world.client.handle(Input::Watched(true), NOW);
        world.client.connect_all(NOW);
        world.run();
        world
    }

    /// A client that is connected to a server with these capabilities.
    pub fn online(caps: &str) -> Self {
        let mut world = Self::new(settings());
        world.register(caps, "");
        world
    }

    /// Completes the registration of the last connection.
    pub fn register(&mut self, caps: &str, properties: &str) {
        self.server(&format!(":irc.example.org CAP * LS :{caps}"));
        if !caps.is_empty() {
            let request = self.last("CAP REQ ");
            let names = request.strip_prefix("CAP REQ ").unwrap().trim_start_matches(':');
            self.server(&format!(":irc.example.org CAP * ACK :{names}"));
        }
        self.server(":irc.example.org 001 ada :Welcome to Example");
        if !properties.is_empty() {
            self.server(&format!(":irc.example.org 005 ada {properties} :are supported"));
        }
        self.server(":irc.example.org 422 ada :There is no message of the day");
    }

    /// Does what the client asks the host for.
    pub fn run(&mut self) {
        while let Some(output) = self.client.output() {
            match &output {
                Output::Connect { connection, .. } => self.open.push((*connection, Vec::new())),
                Output::Send(connection, bytes) => {
                    let line = String::from_utf8(bytes.clone()).unwrap();
                    let (line, rest) = line.split_once("\r\n").unwrap();
                    assert_eq!(rest, "");
                    self.lines(*connection).push(line.into());
                    if self.writes {
                        self.client.handle(Input::Written(*connection), self.now);
                    }
                }
                Output::LoadPassword(name) => {
                    let password = Ok(Some(Secret("cat".into())));
                    self.client.handle(Input::Password(name.clone(), password), self.now);
                }
                Output::Changed(change) => self.changes.push(change.clone()),
                _ => {}
            }
            self.outputs.push(output);
        }
        let ids: Vec<_> = self.open.iter().map(|(id, _)| *id).collect();
        for id in ids {
            // The host reports each connection once.
            if self.opened(id) {
                self.client.handle(Input::Opened(id), self.now);
                self.run();
            }
        }
    }

    fn opened(&mut self, id: ConnectionId) -> bool {
        let is_new = |output: &Output| matches!(output, Output::Connect { connection, .. } if *connection == id);
        let place = self.outputs.iter().position(is_new);
        place.map(|place| self.outputs.remove(place)).is_some() && self.accepts()
    }

    /// Whether the server exists. The tests of failures use another host name.
    fn accepts(&self) -> bool {
        let networks = self.client.networks();
        !networks.iter().any(|network| network.settings().host == "nowhere.example")
    }

    pub fn lines(&mut self, connection: ConnectionId) -> &mut Vec<String> {
        &mut self.open.iter_mut().find(|(id, _)| *id == connection).unwrap().1
    }

    pub fn connection(&self) -> ConnectionId {
        self.open.last().unwrap().0
    }

    /// Sends lines from the server of the last connection.
    pub fn server(&mut self, lines: &str) {
        self.server_of(self.connection(), lines);
    }

    pub fn server_of(&mut self, connection: ConnectionId, lines: &str) {
        for line in lines.lines() {
            let bytes = format!("{}\r\n", line.trim_start()).into_bytes();
            self.client.handle(Input::Received(connection, bytes), self.now);
        }
        self.run();
    }

    /// Returns the lines that the client has sent on the last connection since the last call.
    pub fn sent(&mut self) -> Vec<String> {
        std::mem::take(self.lines(self.connection()))
    }

    /// Returns the last line with this start.
    pub fn last(&mut self, start: &str) -> String {
        let id = self.connection();
        let lines = self.lines(id);
        let place = lines.iter().rposition(|line| line.starts_with(start));
        lines.remove(place.unwrap_or_else(|| panic!("no {start} in {lines:?}")))
    }

    /// Lets the time pass, with a tick whenever the client needs one.
    pub fn wait(&mut self, time: i64) {
        let end = self.now + time;
        while let Some(at) = self.client.next_tick(self.now).filter(|at| *at <= end) {
            self.now = at.max(self.now);
            self.client.handle(Input::Tick, self.now);
            self.run();
        }
        self.now = end;
    }

    pub fn lose(&mut self) {
        let closed = Closed::Failed("The connection was reset".into());
        self.client.handle(Input::Closed(self.connection(), closed), self.now);
        self.run();
    }

    pub fn network(&self) -> NetworkId {
        self.client.networks()[0].id()
    }

    pub fn state(&self) -> State {
        self.client.networks()[0].state()
    }

    /// Returns the chat with a name. The chat of the server has no name.
    pub fn chat(&self, name: &str) -> &Chat {
        let networks = self.client.networks();
        let mut chats = networks.iter().flat_map(|network| network.chats());
        chats.find(|chat| chat.name == name).unwrap_or_else(|| panic!("no chat {name}"))
    }

    pub fn has_chat(&self, name: &str) -> bool {
        let networks = self.client.networks();
        networks.iter().any(|network| network.chats().iter().any(|chat| chat.name == name))
    }

    pub fn id(&self, name: &str) -> ChatId {
        self.chat(name).id
    }

    /// Returns the rows of a chat.
    pub fn rows(&self, name: &str) -> Vec<String> {
        let messages = self.chat(name).history.messages();
        messages
            .map(|message| match message.sender.as_str() {
                "" => message.text.clone(),
                sender => format!("{sender}: {}", message.text),
            })
            .collect()
    }

    pub fn say(&mut self, chat: &str, text: &str) -> Option<SendId> {
        let id = self.client.say(self.id(chat), text, self.now);
        self.run();
        id.unwrap_or_else(|problem| panic!("{problem}"))
    }

    /// Joins a channel with some people.
    pub fn join(&mut self, channel: &str) {
        self.say("", &format!("/join {channel}"));
        self.server(&format!(
            ":ada!a@ada.example JOIN {channel}
             :irc.example.org 332 ada {channel} :The topic
             :irc.example.org 353 ada = {channel} :ada @ben +cara
             :irc.example.org 366 ada {channel} :End of the names"
        ));
        self.sent();
    }

    pub fn changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }

    /// Returns the changes without those of the list.
    pub fn main_changes(&mut self) -> Vec<Change> {
        let mut changes = self.changes();
        changes.retain(|change| *change != Change::List);
        changes
    }
}

/// Returns a time in the format of the protocol, in seconds after [`NOW`].
pub fn at(seconds: i64) -> String {
    jiff::Timestamp::from_millisecond(NOW + seconds * SECOND)
        .map(|time| format!("{time:.3}"))
        .unwrap()
}
