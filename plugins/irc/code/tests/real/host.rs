use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

use text_editor_interface::{ConnectionId, Secret};
use wasm_plugin_irc::{Change, Chat, Client, Closed, Input, Output, Positions, Settings, State};

/// The time that a server has for each step.
const TIMEOUT: Duration = Duration::from_secs(20);

fn now() -> i64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

/// A client with real connections, and with a keyring in memory.
pub struct Host {
    pub client: Client,
    pub changes: Vec<Change>,
    passwords: HashMap<String, Secret>,
    sockets: HashMap<ConnectionId, TcpStream>,
    inputs: Receiver<Input>,
    sender: Sender<Input>,
}

impl Host {
    pub fn new(settings: Settings, password: Option<&str>) -> Self {
        let (sender, inputs) = channel();
        let mut host = Self {
            client: Client::new(Vec::new(), Positions::new()),
            changes: Vec::new(),
            passwords: HashMap::new(),
            sockets: HashMap::new(),
            inputs,
            sender,
        };
        host.client.handle(Input::Watched(true), now());
        host.client.add(settings, password.map(|password| Secret(password.into())), now());
        host.run();
        host
    }

    fn run(&mut self) {
        while let Some(output) = self.client.output() {
            match output {
                Output::Connect { connection, host, port, .. } => {
                    self.connect(connection, &format!("{host}:{port}"));
                }
                Output::Send(connection, bytes) => {
                    let socket = self.sockets.get_mut(&connection);
                    if socket.is_some_and(|socket| socket.write_all(&bytes).is_ok()) {
                        self.client.handle(Input::Written(connection), now());
                    }
                }
                Output::Close(connection) => {
                    if let Some(socket) = self.sockets.remove(&connection) {
                        let _ = socket.shutdown(Shutdown::Write);
                    }
                }
                Output::LoadPassword(name) => {
                    let password = self.passwords.get(&name).cloned();
                    self.client.handle(Input::Password(name, Ok(password)), now());
                }
                Output::SavePassword(name, password) => {
                    self.passwords.insert(name, password);
                }
                Output::Changed(change) => self.changes.push(change),
                Output::DeletePassword(_) | Output::SaveSettings | Output::SavePositions => {}
            }
        }
    }

    fn connect(&mut self, connection: ConnectionId, address: &str) {
        let sender = self.sender.clone();
        let failed = move |reason: String| Input::Closed(connection, Closed::Failed(reason));
        let mut socket = match TcpStream::connect(address) {
            Ok(socket) => socket,
            Err(error) => return drop(sender.send(failed(error.to_string()))),
        };
        self.sockets.insert(connection, socket.try_clone().unwrap());
        sender.send(Input::Opened(connection)).unwrap();
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(count @ 1..) = socket.read(&mut bytes) {
                if sender.send(Input::Received(connection, bytes[..count].to_vec())).is_err() {
                    return;
                }
            }
            let _ = sender.send(failed("The server closed the connection".into()));
        });
    }

    /// Handles the inputs until something is the case.
    pub fn until(&mut self, what: &str, is_done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + TIMEOUT;
        while !is_done(self) {
            let states: Vec<_> = self
                .client
                .networks()
                .iter()
                .map(|own| (own.name().to_owned(), own.state()))
                .collect();
            assert!(Instant::now() < end, "not {what}: {states:?} {:?}", self.all_rows());
            self.step(Duration::from_millis(50));
        }
    }

    /// Handles the inputs for a time.
    pub fn wait(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.step(Duration::from_millis(20));
        }
    }

    fn step(&mut self, time: Duration) {
        if let Ok(input) = self.inputs.recv_timeout(time) {
            self.client.handle(input, now());
        }
        if self.client.next_tick(now()).is_some_and(|at| at <= now()) {
            self.client.handle(Input::Tick, now());
        }
        self.run();
    }

    /// Breaks all connections as if the network was gone, and waits for new ones.
    pub fn lose_connections(&mut self) {
        self.lose_connections_during(|| ());
    }

    /// Does something while the client is not connected.
    pub fn lose_connections_during(&mut self, work: impl FnOnce()) {
        for socket in self.sockets.values() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        self.until("offline", |host| {
            let networks = host.client.networks();
            !networks.iter().any(|own| own.state() == State::Online)
        });
        // The server needs a moment to see the end of the connection.
        std::thread::sleep(Duration::from_millis(500));
        work();
        self.until("online again", Self::is_online);
    }

    pub fn is_online(&self) -> bool {
        self.client.networks().iter().all(|own| own.state() == State::Online)
    }

    pub fn find(&self, name: &str) -> Option<&Chat> {
        let networks = self.client.networks();
        networks.iter().flat_map(|network| network.chats()).find(|chat| chat.name == name)
    }

    pub fn chat(&self, name: &str) -> &Chat {
        self.find(name).unwrap_or_else(|| panic!("no chat {name}"))
    }

    pub fn say(&mut self, chat: &str, text: &str) {
        self.client.say(self.chat(chat).id, text, now()).unwrap();
        self.run();
    }

    /// Runs a command in a network with this name.
    pub fn say_in(&mut self, network: &str, text: &str) {
        let networks = self.client.networks();
        let network = networks.iter().find(|own| own.name() == network).unwrap();
        let chat = network.chats()[0].id;
        self.client.say(chat, text, now()).unwrap();
        self.run();
    }

    pub fn see_all(&mut self, name: &str) {
        let chat = self.chat(name);
        let (id, last) = (chat.id, chat.history.last().unwrap().id);
        self.client.see(id, last, now());
        self.run();
    }

    pub fn load_older(&mut self, name: &str) -> bool {
        let is_coming = self.client.load_older(self.chat(name).id, now());
        self.run();
        is_coming
    }

    pub fn watch(&mut self, is_watched: bool) {
        self.client.handle(Input::Watched(is_watched), now());
        self.run();
    }

    /// Returns the messages of people and of the user in a chat.
    pub fn said(&self, name: &str) -> Vec<String> {
        let Some(chat) = self.find(name) else { return Vec::new() };
        let messages = chat.history.messages().filter(|message| !message.sender.is_empty());
        messages.map(|message| format!("{}: {}", message.sender, message.text)).collect()
    }

    fn all_rows(&self) -> Vec<(String, Vec<String>)> {
        let networks = self.client.networks();
        let chats = networks.iter().flat_map(|network| network.chats());
        chats
            .map(|chat| {
                let messages = chat.history.messages();
                let rows = messages.map(|own| format!("{}: {}", own.sender, own.text)).collect();
                (chat.name.clone(), rows)
            })
            .collect()
    }
}

/// Another person on the server, with a simple program.
pub struct Peer {
    socket: TcpStream,
    received: String,
}

impl Peer {
    pub fn new(port: u16, nick: &str) -> Self {
        let socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut peer = Self { socket, received: String::new() };
        peer.send(&format!("NICK {nick}\r\nUSER {nick} 0 * {nick}"));
        peer.wait(" 001 ");
        peer
    }

    pub fn send(&mut self, line: &str) {
        self.socket.write_all(format!("{line}\r\n").as_bytes()).unwrap();
    }

    /// Reads until a line contains this text, and returns the line.
    pub fn wait(&mut self, text: &str) -> String {
        self.lines_until(text).pop().unwrap()
    }

    pub fn lines_until(&mut self, text: &str) -> Vec<String> {
        let mut lines = Vec::new();
        loop {
            while let Some((line, rest)) = self.received.split_once("\r\n") {
                let (line, rest) = (line.to_owned(), rest.to_owned());
                self.received = rest;
                if let Some(token) = line.strip_prefix("PING ") {
                    self.send(&format!("PONG {token}"));
                }
                let is_last = line.contains(text);
                lines.push(line);
                if is_last {
                    return lines;
                }
            }
            let mut bytes = [0; 4096];
            let count = self.socket.read(&mut bytes).unwrap();
            assert_ne!(count, 0, "the server closed the connection before {text}");
            self.received.push_str(&String::from_utf8_lossy(&bytes[..count]));
        }
    }

    pub fn join(&mut self, channel: &str) {
        self.send(&format!("JOIN {channel}"));
        self.wait(" 366 ");
    }
}
