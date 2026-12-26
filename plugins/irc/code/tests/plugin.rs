//! Tests of the whole plugin with its loop, from the commands of the user to a fake server.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::time::Duration;

use text_editor_interface::clock::Clock;
use text_editor_interface::{
    Call, ConnectionId, FromPlugin, Outcome, Problem, ServiceEvent, ToPlugin,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, sleep, timeout};
use wasm_plugin_irc::run;

const NETWORK: &str =
    "[[network]]\nname = \"Example\"\nhost = \"irc.example.org\"\nnick = \"ada\"\n";

struct Host {
    plugin: UnboundedSender<ToPlugin>,
    messages: UnboundedReceiver<FromPlugin>,
    connection: Option<ConnectionId>,
    is_reachable: bool,
}

impl Host {
    fn tell(&self, message: ToPlugin) {
        self.plugin.send(message).unwrap();
    }

    fn command(&self, command: &str) {
        self.tell(ToPlugin::Run { command: command.into(), place: None });
    }

    fn server(&self, lines: &str) {
        let connection = self.connection.unwrap();
        for line in lines.lines() {
            let data = format!("{}\r\n", line.trim_start()).into_bytes();
            self.tell(ToPlugin::Service(ServiceEvent::Received { connection, data }));
        }
    }

    /// Returns the next line for the server, or the reason for which there is none.
    async fn line(&mut self) -> Result<String, &'static str> {
        loop {
            let message = timeout(Duration::from_hours(1), self.messages.recv()).await;
            let message = message.map_err(|_| "nothing")?.ok_or("the end")?;
            let FromPlugin::Call { request, call } = message else { continue };
            let mut sent = None;
            let mut result = Ok(Outcome::Done);
            match call {
                Call::Load { name } => {
                    let content = (name == "networks.toml").then(|| NETWORK.into());
                    result = Ok(Outcome::Loaded(content));
                }
                Call::Connect { connection, .. } if self.is_reachable => {
                    self.connection = Some(connection);
                }
                Call::Connect { .. } => result = Err(Problem::Failed("No route".into())),
                Call::Send { data, .. } => sent = Some(String::from_utf8(data).unwrap()),
                _ => {}
            }
            self.tell(ToPlugin::Replied { request, result });
            if let Some(line) = sent {
                return Ok(line.trim_end().into());
            }
        }
    }

    async fn until(&mut self, start: &str) -> String {
        loop {
            let line = self.line().await.unwrap();
            if line.starts_with(start) {
                return line;
            }
        }
    }
}

/// Runs the plugin with a fake host, in a time that the test controls.
async fn with_host(test: impl AsyncFnOnce(Host)) {
    let (plugin, heard) = unbounded_channel();
    let (editor, messages) = unbounded_channel();
    let start = Instant::now();
    let clock = Clock::with_milliseconds(move || {
        1_798_207_320_000 + i64::try_from(start.elapsed().as_millis()).unwrap()
    });
    let host = Host { plugin, messages, connection: None, is_reachable: true };
    tokio::join!(run(clock, heard, editor), test(host));
}

async fn online(host: &mut Host) {
    host.tell(ToPlugin::Attached { zone: "UTC".into(), width: 60 });
    host.command("irc");
    assert_eq!(host.line().await.unwrap(), "CAP LS 302");
    host.until("USER").await;
    host.server(":irc.example.org 001 ada :Welcome\n:irc.example.org 422 ada :None");
}

#[tokio::test(start_paused = true)]
async fn the_connection_stays_without_a_window_until_the_user_ends_it() {
    with_host(async |mut host| {
        online(&mut host).await;
        host.tell(ToPlugin::Detached);
        for _ in 0..20 {
            let ping = host.until("PING").await;
            host.server(&ping.replace("PING", "PONG irc.example.org"));
        }
        host.tell(ToPlugin::Attached { zone: "UTC".into(), width: 60 });
        host.command("irc-disconnect");
        assert!(host.until("QUIT").await.starts_with("QUIT"));
        assert_eq!(host.line().await, Err("the end"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_silent_server_is_left_and_tried_again() {
    with_host(async |mut host| {
        online(&mut host).await;
        let first = host.connection;
        host.until("PING").await;
        assert_eq!(host.line().await.unwrap(), "CAP LS 302");
        assert_ne!(host.connection, first, "each connection has a new number");
        host.tell(ToPlugin::Detached);
        host.command("irc-disconnect");
        while host.line().await.is_ok() {}
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_network_without_a_route_does_not_keep_the_computer_busy() {
    with_host(async |mut host| {
        host.is_reachable = false;
        host.tell(ToPlugin::Attached { zone: "UTC".into(), width: 60 });
        host.command("irc");
        let start = Instant::now();
        let mut attempts = 0;
        while start.elapsed() < Duration::from_hours(1) {
            match timeout(Duration::from_hours(1), host.messages.recv()).await.unwrap().unwrap() {
                FromPlugin::Call { request, call: Call::Connect { .. } } => {
                    attempts += 1;
                    let result = Err(Problem::Failed("No route".into()));
                    host.tell(ToPlugin::Replied { request, result });
                }
                FromPlugin::Call { request, call: Call::Load { name } } => {
                    let content = (name == "networks.toml").then(|| NETWORK.into());
                    let result = Ok(Outcome::Loaded(content));
                    host.tell(ToPlugin::Replied { request, result });
                }
                _ => {}
            }
        }
        assert!((10..=30).contains(&attempts), "{attempts}");
        sleep(Duration::from_secs(1)).await;
        host.command("irc-disconnect");
        while host.line().await.is_ok() {}
    })
    .await;
}
