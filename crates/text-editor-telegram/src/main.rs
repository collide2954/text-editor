//! The program for Telegram. The editor starts it and talks to it over its input and output, and
//! the user signs in and out with it in a terminal.

use std::io::{self, BufReader, IsTerminal, Write, stdin, stdout};
use std::process::ExitCode;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use text_editor_telegram::{Ask, Clock, Grammers, Keyring, Question, check, leave, serve, sign_in};
use text_editor_telegram_protocol::FromTelegram;
use tokio::runtime::Builder;
use tokio::select;
use tokio::sync::{mpsc as channel, oneshot};
use tokio::task::spawn_blocking;
use tokio::time::sleep;

const USAGE: &str = "\
Use: text-editor-telegram sign-in | sign-out | check

sign-in   asks for your api_id, your phone number and a code
sign-out  ends the session and deletes its key from this computer
check     says how many chats there are, and changes nothing

Without a word after it, the program talks to text-editor.";

/// How long the last message can take after the editor has gone.
const GRACE: Duration = Duration::from_secs(10);

fn main() -> ExitCode {
    // The text of a panic could hold a message or a secret, so only its place comes out.
    std::panic::set_hook(Box::new(|panic| {
        let place = panic.location().map_or_default(ToString::to_string);
        eprintln!("text-editor-telegram stopped because of a mistake in it, at {place}");
    }));
    let words: Vec<String> = std::env::args().skip(1).collect();
    let result = match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] if !stdin().is_terminal() => talk().map_err(|error| error.to_string()),
        ["sign-in"] => run(async |vault| sign_in(&Grammers, vault, &mut Terminal).await),
        ["sign-out"] => run(async |vault| leave(&Grammers, vault).await.map(show)),
        ["check"] => run(async |vault| check(&Grammers, vault, &Clock::system()).await.map(show)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", error.trim_end_matches('.').to_owned() + ".");
            ExitCode::FAILURE
        }
    }
}

#[expect(clippy::needless_pass_by_value, reason = "it follows map")]
fn show(line: String) {
    println!("{line}");
}

/// Runs a command for the user. All work happens on this thread.
fn run(command: impl AsyncFnOnce(&Arc<Keyring>) -> Result<(), String>) -> Result<(), String> {
    let runtime = Builder::new_current_thread().enable_all().build();
    let runtime = runtime.map_err(|error| error.to_string())?;
    let result = runtime.block_on(command(&Arc::default()));
    runtime.shutdown_background();
    result
}

/// Answers the editor until it closes the input.
fn talk() -> io::Result<()> {
    let runtime = Builder::new_current_thread().enable_all().build()?;
    let (calls, requests) = channel::unbounded_channel();
    let (closing, closed) = oneshot::channel::<()>();
    thread::spawn(move || {
        let mut input = BufReader::new(stdin());
        while let Ok(Some(request)) = text_editor_protocol::read(&mut input) {
            if calls.send(request).is_err() {
                break;
            }
        }
        drop(closing);
    });
    // The editor can be slow to read, and the connection to Telegram goes on meanwhile.
    let (tell, told) = mpsc::channel::<FromTelegram>();
    let writer = thread::spawn(move || {
        let mut output = stdout().lock();
        told.iter().try_for_each(|message| text_editor_protocol::write(&mut output, &message))
    });
    runtime.block_on(async {
        let vault = Arc::new(Keyring::default());
        let clock = Clock::system();
        let tell = move |message| drop(tell.send(message));
        select! {
            () = serve(&Grammers, &vault, &clock, requests, tell) => {}
            () = async { let _ = closed.await; sleep(GRACE).await } => {}
        }
    });
    runtime.shutdown_background();
    writer.join().unwrap_or(Ok(()))
}

/// The user in front of the terminal.
struct Terminal;

impl Ask for Terminal {
    async fn ask(&mut self, question: &Question) -> io::Result<String> {
        let (text, is_hidden) = (question.text(), question.is_hidden());
        let answer = spawn_blocking(move || {
            if is_hidden {
                return rpassword::prompt_password(text);
            }
            print!("{text}");
            stdout().flush()?;
            let mut answer = String::new();
            match stdin().read_line(&mut answer)? {
                0 => Err(io::Error::new(io::ErrorKind::UnexpectedEof, "You are not signed in")),
                _ => Ok(answer),
            }
        });
        answer.await.map_err(io::Error::other)?
    }

    fn say(&mut self, line: &str) {
        println!("{line}");
    }
}
