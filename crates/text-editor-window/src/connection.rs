use std::io::{self, BufReader, BufWriter, ErrorKind};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use text_editor_protocol::{
    Answer, Call, Event, FromHost, Problem, Reply, Request, VERSION, read, write,
};

/// A message from the host, or the reason why the connection closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    Reply(Reply),
    Event(Event),
    Closed(String),
}

/// The connection to a host process. Dropping it closes the input of the host, which then exits.
#[derive(Debug)]
pub struct Connection {
    calls: Sender<Request>,
}

impl Connection {
    /// Starts a host on a separate thread. The handshake is the first request, and all requests
    /// wait in a queue until the host runs.
    pub fn start(
        prepare: impl FnOnce() -> io::Result<Command> + Send + 'static,
        tell: impl FnMut(News) + Send + 'static,
    ) -> Self {
        let (calls, waiting) = channel();
        let connection = Self { calls };
        connection.send(Request { id: 0, call: Call::Hello { version: VERSION } });
        thread::spawn(move || {
            let tell = Arc::new(Mutex::new(tell));
            let reason = prepare()
                .and_then(|command| talk(command, waiting, &tell))
                .unwrap_or_else(|error| format!("The host did not start: {error}"));
            lock(&tell)(News::Closed(reason));
        });
        connection
    }

    /// Queues a request for the host without blocking.
    pub fn send(&self, request: Request) {
        let _ = self.calls.send(request);
    }
}

fn talk(
    mut command: Command,
    waiting: Receiver<Request>,
    tell: &Arc<Mutex<impl FnMut(News) + Send + 'static>>,
) -> io::Result<String> {
    let mut host = quiet(&mut command).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let (Some(input), Some(output)) = (host.stdin.take(), host.stdout.take()) else {
        return Err(ErrorKind::BrokenPipe.into());
    };
    let teller = Arc::clone(tell);
    thread::spawn(move || {
        let mut input = BufWriter::new(input);
        while let Ok(call) = waiting.recv() {
            match write(&mut input, &call) {
                Ok(()) => {}
                // Without an edit, the host would have another text than the window. A new host reads
                // the whole text.
                Err(error) if error.kind() == ErrorKind::InvalidData && !is_edit(&call.call) => {
                    let problem = Problem::System("The text is too large for a file".into());
                    lock(&teller)(News::Reply(Reply { id: call.id, result: Err(problem) }));
                }
                Err(_) => break,
            }
        }
    });
    let mut output = BufReader::new(output);
    let reason = loop {
        match read(&mut output) {
            Ok(Some(FromHost::Reply(Reply { id: 0, result: Ok(Answer::Hello { .. }) }))) => {}
            Ok(Some(FromHost::Reply(Reply { id: 0, result: Err(Problem::Version { host }) }))) => {
                break format!(
                    "The host uses protocol version {host}, but the window uses {VERSION}"
                );
            }
            Ok(Some(FromHost::Reply(reply))) => lock(tell)(News::Reply(reply)),
            Ok(Some(FromHost::Event(event))) => lock(tell)(News::Event(event)),
            Ok(None) => break "The host process exited".to_owned(),
            Err(error) => break format!("The connection to the host failed: {error}"),
        }
    };
    drop(output);
    // After a version mismatch or a read error, the host does not exit by itself.
    let _ = host.kill();
    host.wait()?;
    Ok(reason)
}

const fn is_edit(call: &Call) -> bool {
    matches!(call, Call::Edit { .. } | Call::Replace { .. })
}

fn lock<T>(tell: &Mutex<T>) -> MutexGuard<'_, T> {
    tell.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Prevents Windows from opening a console window for the program.
pub fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}
