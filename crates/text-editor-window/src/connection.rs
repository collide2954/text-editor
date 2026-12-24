use std::io::{self, BufReader, BufWriter, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use sha2::{Digest, Sha256};
use text_editor_protocol::{
    Answer, Call, Event, FromHost, Problem, Reply, Request, VERSION, read, write,
};

/// What the host says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    Reply(Reply),
    Event(Event),
    Closed(String),
}

/// A running host. It ends when this value goes away.
#[derive(Debug)]
pub struct Connection {
    calls: Sender<Request>,
}

impl Connection {
    /// Starts a host and greets it, all on a thread of its own. Calls wait until the host runs.
    pub fn start(
        prepare: impl FnOnce() -> io::Result<Command> + Send + 'static,
        mut tell: impl FnMut(News) + Send + 'static,
    ) -> Self {
        let (calls, waiting) = channel();
        let connection = Self { calls };
        connection.send(Request { id: 0, call: Call::Hello { version: VERSION } });
        thread::spawn(move || {
            let reason = prepare()
                .and_then(|command| talk(command, waiting, &mut tell))
                .unwrap_or_else(|error| format!("The host did not start: {error}"));
            tell(News::Closed(reason));
        });
        connection
    }

    /// Hands a call to the host without a wait.
    pub fn send(&self, request: Request) {
        let _ = self.calls.send(request);
    }
}

fn talk(
    mut command: Command,
    waiting: Receiver<Request>,
    tell: &mut impl FnMut(News),
) -> io::Result<String> {
    let mut host = quiet(&mut command).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let (Some(input), Some(output)) = (host.stdin.take(), host.stdout.take()) else {
        return Err(io::ErrorKind::BrokenPipe.into());
    };
    thread::spawn(move || {
        let mut input = BufWriter::new(input);
        while let Ok(call) = waiting.recv() {
            if write(&mut input, &call).is_err() {
                break;
            }
        }
    });
    let mut output = BufReader::new(output);
    let reason = loop {
        match read(&mut output) {
            Ok(Some(FromHost::Reply(Reply { id: 0, result: Ok(Answer::Hello { .. }) }))) => {}
            Ok(Some(FromHost::Reply(Reply { id: 0, result: Err(Problem::Version { host }) }))) => {
                break format!("The host speaks version {host}, and the window {VERSION}");
            }
            Ok(Some(FromHost::Reply(reply))) => tell(News::Reply(reply)),
            Ok(Some(FromHost::Event(event))) => tell(News::Event(event)),
            Ok(None) => break "The host has ended".to_owned(),
            Err(error) => break format!("The connection to the host broke: {error}"),
        }
    };
    drop(output);
    host.wait()?;
    Ok(reason)
}

const FOLDER: &str = "~/.local/share/text-editor";

fn file(program: &[u8]) -> String {
    let name = format!("{:x}", Sha256::digest(program));
    format!("{FOLDER}/host-{}", &name[..16])
}
/// The command that starts an installed host. The shell is a command that runs a line of `sh`.
///
/// The host gets the paths of a login. What the start files print goes to the errors, because the
/// output belongs to the host.
pub fn start_command(mut shell: Command, program: &[u8]) -> Command {
    let line = format!("exec {} >&3 3>&-", file(program));
    shell.arg(format!("exec 3>&1 >&2; exec \"${{SHELL:-sh}}\" -lc '{line}'"));
    shell
}

/// Copies the host to a machine when it is not there yet, and says whether it did.
pub fn install(shell: impl Fn() -> Command, program: &[u8]) -> io::Result<bool> {
    let file = file(program);
    let mut test = shell();
    test.arg(format!("test -x {file}"));
    if quiet(&mut test).stdin(Stdio::null()).status()?.success() {
        return Ok(false);
    }
    let mut copy = shell();
    copy.arg(format!(
        "set -e; mkdir -p {FOLDER}; cat > {file}.new; chmod 755 {file}.new; mv {file}.new {file}"
    ));
    let mut copy: Child = quiet(&mut copy).stdin(Stdio::piped()).spawn()?;
    let sent = copy.stdin.take().map_or(Ok(()), |mut input| input.write_all(program));
    let status = copy.wait()?;
    sent?;
    if status.success() { Ok(true) } else { Err(io::Error::other("the host was not copied")) }
}

/// Keeps Windows from opening a console for the program.
fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}
