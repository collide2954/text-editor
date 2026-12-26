//! A plugin for the tests of the host. Each command does one thing, and the plugin tells the result
//! with `Say`.
#![cfg(target_os = "wasi")]

use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use text_editor_interface::{
    Answer, Call, Form, FromPlugin, Problem, QuestionId, RequestId, ToPlugin, connect, decode,
    receive, send,
};
use tokio::net::TcpStream;
use tokio::time::timeout;

text_editor_interface::plugin!(run);

fn run() -> io::Result<()> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(serve())
}

async fn serve() -> io::Result<()> {
    let (mut input, mut output) = connect().await?.into_split();
    let mut windows = 0;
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
                Some(("connect", address)) => FromPlugin::Say(reach(address).await),
                _ => FromPlugin::Say(format!("{windows} {command}")),
            },
            ToPlugin::Answered { answer: Some(Answer::File(file)), .. } => {
                let call = Call::Read { file: file.file, start: 1, length: 3 };
                FromPlugin::Call { request: RequestId(2), call }
            }
            ToPlugin::Replied { result: Err(Problem::Failed(reason)), .. } => {
                FromPlugin::Say(reason)
            }
            ToPlugin::Replied { result, .. } => FromPlugin::Say(format!("{result:?}")),
            _ => continue,
        };
        send(&mut output, &answer).await?;
    }
    Ok(())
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
