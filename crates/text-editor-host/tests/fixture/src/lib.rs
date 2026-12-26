//! A plugin for the tests of the host. Each command does one thing, and the plugin tells the result
//! with `Say`.
#![cfg(target_os = "wasi")]

mod documents;

use std::io::{self, ErrorKind};
use std::net::{SocketAddr, ToSocketAddrs};
use std::time::Duration;

use text_editor_interface::{
    Answer, Call, ConnectionId, FileId, FolderId, Form, FromPlugin, Outcome, PlannedFile, Problem,
    Program, QuestionId, RequestId, Security, ServiceEvent, ToPlugin, connect, decode, receive,
    send,
};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::time::timeout;

use documents::Documents;

/// The time in which something has to arrive from the network.
const ARRIVAL: Duration = Duration::from_secs(5);

text_editor_interface::plugin!(run);

fn run() -> io::Result<()> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(serve())
}

async fn serve() -> io::Result<()> {
    let (mut input, mut output) = connect().await?.into_split();
    let (mut windows, mut total) = (0, 0);
    let (mut listener, mut socket) = (None, None);
    let mut documents = Documents::default();
    while let Some(body) = receive(&mut input).await? {
        let message = decode(&body)?;
        for answer in documents.hear(&message) {
            send(&mut output, &answer).await?;
        }
        let answer = match message {
            ToPlugin::Attached { zone, width } => {
                windows += 1;
                FromPlugin::Say(format!("window {windows} in {zone} with {width} cells"))
            }
            // This is for the next window, but the host does not keep it.
            ToPlugin::Detached => FromPlugin::Say("no window".into()),
            ToPlugin::Run { command, place: None } => match command.split_once(' ') {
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
                None if command == "ask-folder" => FromPlugin::Ask {
                    question: QuestionId(8),
                    label: "Folder: ".into(),
                    form: Form::Folder,
                },
                None if command == "total" => FromPlugin::Say(format!("{total} bytes")),
                None if command == "accept" => FromPlugin::Say(accept(listener.as_ref()).await),
                None if command == "hear" => FromPlugin::Say(hear(socket.as_ref()).await),
                Some(("depth", levels)) => {
                    let levels = levels.parse().unwrap_or(0);
                    FromPlugin::Say(depth(levels, [0.5; 6].map(std::hint::black_box)).to_string())
                }
                Some(("connect", address)) => FromPlugin::Say(reach(address).await),
                Some(("listen", address)) => {
                    FromPlugin::Say(match TcpListener::bind(address).await {
                        Ok(new) => format!("port {}", listener.insert(new).local_addr()?.port()),
                        Err(error) => format!("{:?}", error.kind()),
                    })
                }
                Some(("bind", address)) => FromPlugin::Say(match UdpSocket::bind(address).await {
                    Ok(new) => format!("port {}", socket.insert(new).local_addr()?.port()),
                    Err(error) => format!("{:?}", error.kind()),
                }),
                Some(("tell", address)) => {
                    let Some(socket) = &socket else { return Err(io::Error::other("no socket")) };
                    let mut addresses = address.to_socket_addrs()?.filter(SocketAddr::is_ipv4);
                    let address = addresses.next().ok_or(ErrorKind::NotFound)?;
                    let sent = socket.send_to(b"hello", address).await;
                    FromPlugin::Say(format!("{:?}", sent.map_err(|error| error.kind())))
                }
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
            ToPlugin::RunIn { command, project }
            | ToPlugin::RunAt { command, project: Some(project), .. } => {
                match in_project(&command, &project.folder) {
                    Some(call) => FromPlugin::Call { request: PROGRAM, call },
                    None => FromPlugin::Say(format!("{command} {project:?}")),
                }
            }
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
            ToPlugin::Answered { answer: Some(Answer::Folder(path)), .. } => FromPlugin::Say(path),
            ToPlugin::Replied { result: Err(Problem::Failed(reason)), .. } => {
                FromPlugin::Say(reason)
            }
            ToPlugin::Replied {
                result: Err(Problem::Untrusted { certificate, reason }), ..
            } => FromPlugin::Say(format!("{certificate:?} {reason}")),
            ToPlugin::Replied { result: Ok(Outcome::Loaded(Some(content))), .. } => {
                FromPlugin::Say(String::from_utf8_lossy(&content).into_owned())
            }
            ToPlugin::Replied { result: Ok(Outcome::Folder(folder)), .. } => {
                let files = folder.files.iter();
                let files: Vec<_> = files.map(|file| (file.size, file.is_complete)).collect();
                FromPlugin::Say(format!("{} {files:?}", folder.name))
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
        // The folder has the files `a/b.txt` and `c.txt` with at most 10 bytes.
        "create" | "open" => Call::OpenFolder {
            name: first.into(),
            files: [&["a", "b.txt"][..], &["c.txt"]]
                .map(|path| PlannedFile {
                    path: path.iter().map(|name| (*name).to_owned()).collect(),
                    size: 10,
                })
                .to_vec(),
            is_known: name == "open",
        },
        "put" => Call::Write {
            file: FileId(first.parse().ok()?),
            start: words.next()?.parse().ok()?,
            content: words.next()?.into(),
        },
        "finish" => Call::Finish { file: FileId(first.parse().ok()?), is_complete: true },
        "sync" => Call::Sync { folder: FolderId(first.parse().ok()?) },
        "close" => Call::CloseFolder { folder: FolderId(first.parse().ok()?) },
        "remove" => Call::DeleteFolder { folder: FolderId(first.parse().ok()?) },
        "load" => Call::Load { name: first.into() },
        "save" => Call::Save { name: first.into(), content: words.next()?.into() },
        "part" => Call::ReadPart { path: first.into(), start: 1, length: 3 },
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
        "document" => Call::OpenDocument { path: rest.into() },
        _ => return None,
    })
}

/// Connects to an address, and returns the kind of the error.
async fn reach(address: &str) -> String {
    let Ok(address) = address.parse::<SocketAddr>() else { return "no address".into() };
    match timeout(ARRIVAL, TcpStream::connect(address)).await {
        Ok(Ok(_)) => "connected".into(),
        Ok(Err(error)) => format!("{:?}", error.kind()),
        Err(_) => "no response".into(),
    }
}

/// Waits for a connection, and returns its data.
async fn accept(listener: Option<&TcpListener>) -> String {
    let Some(listener) = listener else { return "no listener".into() };
    let mut text = String::new();
    let heard =
        timeout(ARRIVAL, async { listener.accept().await?.0.read_to_string(&mut text).await });
    match heard.await {
        Ok(Ok(_)) => format!("heard {text}"),
        Ok(Err(error)) => format!("{:?}", error.kind()),
        Err(_) => "no connection".into(),
    }
}

/// Waits for a message without a connection.
async fn hear(socket: Option<&UdpSocket>) -> String {
    let Some(socket) = socket else { return "no socket".into() };
    let mut text = [0; 100];
    match timeout(ARRIVAL, socket.recv_from(&mut text)).await {
        Ok(Ok((length, _))) => format!("heard {}", String::from_utf8_lossy(&text[..length])),
        Ok(Err(error)) => format!("{:?}", error.kind()),
        Err(_) => "no message".into(),
    }
}

/// Calls itself for each level, and needs all of its values after the inner call.
fn depth(levels: u32, [a, b, c, d, e, f]: [f64; 6]) -> f64 {
    if levels == 0 { a } else { depth(levels - 1, [b, c, d, e, f, a]) + (a - b) * c * d * e * f }
}
