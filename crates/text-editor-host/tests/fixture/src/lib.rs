//! A plugin for the tests of the host. Each command does one thing, and the plugin tells the result
//! with `Say`.
#![cfg(target_os = "wasi")]

use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use text_editor_interface::{
    Answer, Call, ConnectionId, Form, FromPlugin, Outcome, Problem, Program, QuestionId, RequestId,
    Security, ServiceEvent, ToPlugin, connect, decode, receive, send,
};
use tokio::net::TcpStream;
use tokio::time::timeout;

text_editor_interface::plugin!(run);

fn run() -> io::Result<()> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(serve())
}

async fn serve() -> io::Result<()> {
    let (mut input, mut output) = connect().await?.into_split();
    let (mut windows, mut total) = (0, 0);
    while let Some(body) = receive(&mut input).await? {
        let answer = match decode(&body)? {
            ToPlugin::Attached { zone, width } => {
                windows += 1;
                FromPlugin::Say(format!("window {windows} in {zone} with {width} cells"))
            }
            // This is for the next window, but the host does not keep it.
            ToPlugin::Detached => FromPlugin::Say("no window".into()),
            ToPlugin::Run { command, .. } => match command.split_once(' ') {
                None if command == "end" => return Ok(()),
                None if command == "fail" => return Err(io::Error::other("no reason")),
                None if command == "wait" => loop {
                    std::hint::spin_loop();
                },
                None if command == "arguments" => {
                    let count = std::env::args().count() + std::env::vars().count();
                    let folder = std::fs::read_dir("/").err().map(|error| error.kind());
                    FromPlugin::Say(format!("{count} words, {folder:?}"))
                }
                None if command == "secret" => {
                    let call = Call::LoadSecret { name: "a".into() };
                    FromPlugin::Call { request: RequestId(1), call }
                }
                None if command == "ask" => FromPlugin::Ask {
                    question: QuestionId(7),
                    label: "File: ".into(),
                    form: Form::File,
                },
                None if command == "total" => FromPlugin::Say(format!("{total} bytes")),
                Some(("connect", address)) => FromPlugin::Say(reach(address).await),
                Some(("sleep", seconds)) => {
                    std::thread::sleep(Duration::from_secs(seconds.parse().unwrap_or_default()));
                    continue;
                }
                // Each part of the data has 64 KiB.
                Some(("flood", count)) => {
                    let data = vec![b'a'; 64 * 1024];
                    for _ in 0..count.parse().unwrap_or(0) {
                        let call = Call::Send { connection: ConnectionId(1), data: data.clone() };
                        send(&mut output, &FromPlugin::Call { request: RequestId(3), call })
                            .await?;
                    }
                    continue;
                }
                Some(_) if let Some(call) = service(&command) => {
                    FromPlugin::Call { request: RequestId(4), call }
                }
                _ => FromPlugin::Say(format!("{windows} {command}")),
            },
            ToPlugin::RunIn { command, project } => match in_project(&command, &project.folder) {
                Some(call) => FromPlugin::Call { request: PROGRAM, call },
                None => FromPlugin::Say(format!("{command} {project:?}")),
            },
            ToPlugin::Service(ServiceEvent::Printed { stream, text, .. }) => {
                let text = String::from_utf8_lossy(&text);
                FromPlugin::Say(format!("{stream:?} {text}"))
            }
            ToPlugin::Replied { result: Ok(Outcome::Names(names)), .. } => {
                FromPlugin::Say(names.join(" "))
            }
            ToPlugin::Answered { answer: Some(Answer::File(file)), .. } => {
                let call = Call::Read { file: file.file, start: 1, length: 3 };
                FromPlugin::Call { request: RequestId(2), call }
            }
            ToPlugin::Replied { result: Err(Problem::Failed(reason)), .. } => {
                FromPlugin::Say(reason)
            }
            ToPlugin::Replied {
                result: Err(Problem::Untrusted { certificate, reason }), ..
            } => FromPlugin::Say(format!("{certificate:?} {reason}")),
            ToPlugin::Replied { result: Ok(Outcome::Loaded(Some(content))), .. } => {
                FromPlugin::Say(String::from_utf8_lossy(&content).into_owned())
            }
            ToPlugin::Service(ServiceEvent::Received { connection, data }) => {
                total += data.len();
                if data.len() > 100 {
                    continue;
                }
                let text = String::from_utf8_lossy(&data);
                FromPlugin::Say(format!("{} received {text}", connection.0))
            }
            ToPlugin::Service(ServiceEvent::Disconnected { connection, reason }) => {
                FromPlugin::Say(format!("{} ended {reason:?}", connection.0))
            }
            ToPlugin::Replied { result, .. } => FromPlugin::Say(format!("{result:?}")),
            _ => continue,
        };
        send(&mut output, &answer).await?;
    }
    Ok(())
}

/// Returns the call of a command, such as `dial 1 localhost 6697 tls` or `save a.txt one`. After
/// `tls`, a certificate can follow in the form that `Debug` writes.
fn service(command: &str) -> Option<Call> {
    let mut words = command.splitn(5, ' ');
    let (name, first) = (words.next()?, words.next()?);
    let connection = ConnectionId(first.parse().unwrap_or_default());
    Some(match name {
        "dial" => {
            let (host, port) = (words.next()?.into(), words.next()?.parse().ok()?);
            let security = match words.next()?.strip_prefix("tls") {
                None => Security::Plain,
                Some(hash) => {
                    let bytes = hash.trim_matches([' ', '[', ']']).split(", ");
                    let bytes: Option<Vec<u8>> = bytes.map(|byte| byte.parse().ok()).collect();
                    Security::Tls { trusted: bytes.and_then(|bytes| bytes.try_into().ok()) }
                }
            };
            Call::Connect { connection, host, port, security }
        }
        "write" => Call::Send { connection, data: words.next()?.into() },
        "hang" => Call::Disconnect { connection },
        "load" => Call::Load { name: first.into() },
        "save" => Call::Save { name: first.into(), content: words.next()?.into() },
        _ => return None,
    })
}

/// The request of each call in a project.
const PROGRAM: RequestId = RequestId(10);

/// Returns the call of a command, such as `read /a/b` or `start tool one two`.
fn in_project(command: &str, folder: &str) -> Option<Call> {
    let (name, rest) = command.split_once(' ')?;
    let program = || {
        let mut words = rest.split(' ').map(str::to_owned);
        let name = words.next().unwrap_or_default();
        Program { name, arguments: words.collect(), folder: folder.into() }
    };
    Some(match name {
        "read" => Call::ReadFile { path: rest.into() },
        "list" => Call::ListFolder { path: rest.into() },
        "start" => {
            let variables = vec![("FIXTURE".to_owned(), "set".to_owned())];
            Call::Start { program: program(), variables }
        }
        "stop" => Call::Stop { request: PROGRAM },
        "terminal" => Call::RunInTerminal(program()),
        _ => return None,
    })
}

/// Connects to an address, and returns the kind of the error.
async fn reach(address: &str) -> String {
    let Ok(address) = address.parse::<SocketAddr>() else { return "no address".into() };
    match timeout(Duration::from_secs(5), TcpStream::connect(address)).await {
        Ok(Ok(_)) => "connected".into(),
        Ok(Err(error)) => format!("{:?}", error.kind()),
        Err(_) => "no response".into(),
    }
}
