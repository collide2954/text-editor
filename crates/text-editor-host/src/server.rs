//! A client of a language server.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use serde_json::{Value, json};
use text_editor_protocol::{Event, Fault, FileId};
use text_editor_text::{Change, Place, Text};

/// How many older texts stay, for faults that belong to one of them.
const OLD_TEXTS: usize = 100;
const NOT_KNOWN: i32 = -32601;

/// What happens to a file with a language server.
#[derive(Debug)]
pub enum Job {
    Open(FileId, PathBuf, Text),
    Edit(FileId, Change),
    Save(FileId),
    Close(FileId),
    /// A message of the server, or why there are no more.
    Heard(Result<Value, String>),
    Stop,
}

/// A running language server. It ends when this value goes away.
#[derive(Debug)]
pub struct Server {
    jobs: Sender<Job>,
}

impl Server {
    /// Starts the program in the folder of the project, on a thread of its own.
    pub fn start(
        program: String,
        language: String,
        root: PathBuf,
        tell: impl Fn(Event) + Send + 'static,
    ) -> Self {
        let (jobs, waiting) = channel();
        let heard = jobs.clone();
        thread::spawn(move || {
            if let Err(error) = run(&program, language, &root, heard, &waiting, &tell) {
                tell(Event::Notice(format!("{program} does not run: {error}")));
            }
        });
        Self { jobs }
    }

    pub fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.send(Job::Stop);
    }
}

fn run(
    program: &str,
    language: String,
    root: &Path,
    heard: Sender<Job>,
    jobs: &Receiver<Job>,
    tell: &impl Fn(Event),
) -> io::Result<()> {
    let mut command = Command::new(program);
    command.current_dir(root);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = quiet(&mut command).spawn()?;
    let (Some(input), Some(output), Some(errors)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(ErrorKind::BrokenPipe.into());
    };
    let complaint = thread::spawn(move || {
        let lines = BufReader::new(errors).lines().map_while(Result::ok);
        lines.filter(|line| !line.trim().is_empty()).last()
    });
    listen(output, heard);
    let mut client = Client::new(input, language, tell);
    let result = client.greet(root).and_then(|()| client.work(jobs));
    drop(client);
    let _ = child.kill();
    child.wait()?;
    match (result, complaint.join().ok().flatten()) {
        (Err(_), Some(complaint)) => Err(io::Error::other(complaint)),
        (result, _) => result,
    }
}

fn listen(output: impl Read + Send + 'static, heard: Sender<Job>) {
    thread::spawn(move || {
        let mut output = BufReader::new(output);
        loop {
            let message = receive(&mut output).map_err(|error| error.to_string());
            let is_last = message.is_err();
            if heard.send(Job::Heard(message)).is_err() || is_last {
                break;
            }
        }
    });
}

struct Open {
    uri: String,
    path: PathBuf,
    /// The text after each of the last edits, with their number.
    texts: Vec<(u64, Text)>,
}

impl Open {
    fn newest(&self) -> (u64, Text) {
        self.texts.last().cloned().unwrap_or_default()
    }
}

struct Client<'a, Input, Tell> {
    input: Input,
    language: String,
    tell: &'a Tell,
    files: BTreeMap<FileId, Open>,
    counts_utf16: bool,
}

impl<'a, Input: Write, Tell: Fn(Event)> Client<'a, Input, Tell> {
    const fn new(input: Input, language: String, tell: &'a Tell) -> Self {
        Self { input, language, tell, files: BTreeMap::new(), counts_utf16: true }
    }

    fn greet(&mut self, root: &Path) -> io::Result<()> {
        let root = uri(root);
        let parameters = json!({
            "processId": std::process::id(),
            "clientInfo": { "name": "text-editor" },
            "rootUri": root,
            "workspaceFolders": [{ "uri": root, "name": "project" }],
            "capabilities": {
                "general": { "positionEncodings": ["utf-32", "utf-16"] },
                "textDocument": {
                    "synchronization": { "didSave": true },
                    "publishDiagnostics": { "versionSupport": true },
                },
            },
        });
        self.write(json!({ "id": 0, "method": "initialize", "params": parameters }))
    }

    fn work(&mut self, jobs: &Receiver<Job>) -> io::Result<()> {
        // The server takes files only after its answer to the greeting.
        let mut early = Some(Vec::new());
        while let Ok(job) = jobs.recv() {
            match (job, &mut early) {
                (Job::Stop, _) => break,
                (Job::Heard(message), _) => {
                    let message = message.map_err(io::Error::other)?;
                    if message["id"] == 0 && message["method"].is_null() {
                        let encoding = &message["result"]["capabilities"]["positionEncoding"];
                        self.counts_utf16 = encoding != "utf-32";
                        self.notify("initialized", json!({}))?;
                        for job in early.take().unwrap_or_default() {
                            self.pass(job)?;
                        }
                    } else {
                        self.hear(&message)?;
                    }
                }
                (job, Some(early)) => early.push(job),
                (job, None) => self.pass(job)?,
            }
        }
        Ok(())
    }

    fn pass(&mut self, job: Job) -> io::Result<()> {
        match job {
            Job::Open(id, path, text) => {
                let uri = uri(&path);
                let document = json!({
                    "uri": uri,
                    "languageId": self.language,
                    "version": 0,
                    "text": text.to_string(),
                });
                self.files.insert(id, Open { uri, path, texts: vec![(0, text)] });
                self.notify("textDocument/didOpen", json!({ "textDocument": document }))
            }
            Job::Edit(id, change) => {
                let Some(file) = self.files.get_mut(&id) else { return Ok(()) };
                let (edits, mut text) = file.newest();
                let place = |position| place(&text, position, self.counts_utf16);
                // From the end to the start, so that no edit moves the places of the next one.
                let changes = change.edits().iter().rev().map(|edit| {
                    let (start, end) = (place(edit.range.start), place(edit.range.end));
                    json!({ "range": { "start": start, "end": end }, "text": edit.text })
                });
                let changes: Vec<_> = changes.collect();
                change.apply(&mut text).map_err(io::Error::other)?;
                file.texts.push((edits + 1, text));
                if file.texts.len() > OLD_TEXTS {
                    file.texts.remove(0);
                }
                let document = json!({ "uri": file.uri, "version": edits + 1 });
                let parameters = json!({ "textDocument": document, "contentChanges": changes });
                self.notify("textDocument/didChange", parameters)
            }
            Job::Save(id) => self.name("textDocument/didSave", id),
            Job::Close(id) => {
                self.name("textDocument/didClose", id)?;
                self.files.remove(&id);
                Ok(())
            }
            Job::Heard(_) | Job::Stop => Ok(()),
        }
    }

    fn hear(&mut self, message: &Value) -> io::Result<()> {
        let parameters = &message["params"];
        match (message["method"].as_str(), message.get("id")) {
            (Some("textDocument/publishDiagnostics"), _) => self.faults(parameters),
            (Some("window/showMessage"), _) if parameters["type"] == 1 => {
                let text = parameters["message"].as_str().unwrap_or_default();
                (self.tell)(Event::Notice(text.to_owned()));
            }
            (Some("client/registerCapability" | "client/unregisterCapability"), Some(id)) => {
                return self.write(json!({ "id": id, "result": null }));
            }
            (Some("workspace/configuration"), Some(id)) => {
                let count = parameters["items"].as_array().map_or(0, Vec::len);
                return self.write(json!({ "id": id, "result": vec![Value::Null; count] }));
            }
            (Some(method), Some(id)) => {
                let error = json!({ "code": NOT_KNOWN, "message": method });
                return self.write(json!({ "id": id, "error": error }));
            }
            _ => {}
        }
        Ok(())
    }

    fn faults(&self, parameters: &Value) {
        let Some(path) = parameters["uri"].as_str().and_then(path) else { return };
        let Some((id, file)) = self.files.iter().find(|(_, file)| same(&file.path, &path)) else {
            return;
        };
        let version = parameters["version"].as_u64();
        let known = file.texts.iter().find(|(edits, _)| Some(*edits) == version).cloned();
        let (edits, text) = known.unwrap_or_else(|| file.newest());
        let position = |value: &Value| {
            let number = |name| value[name].as_u64().and_then(|value| usize::try_from(value).ok());
            let place = Place { line: number("line")?, column: number("character")? };
            Some(if self.counts_utf16 { text.position_utf16(place) } else { text.position(place) })
        };
        let faults = parameters["diagnostics"].as_array().into_iter().flatten();
        let faults = faults.filter(|fault| fault["severity"].as_u64().unwrap_or(1) <= 2);
        let faults = faults.filter_map(|fault| {
            Some(Fault {
                start: position(&fault["range"]["start"])?,
                end: position(&fault["range"]["end"])?,
                is_error: fault["severity"] != 2,
                message: fault["message"].as_str()?.to_owned(),
            })
        });
        (self.tell)(Event::Faults { file: *id, edits, faults: faults.collect() });
    }

    fn name(&mut self, method: &str, file: FileId) -> io::Result<()> {
        let Some(file) = self.files.get(&file) else { return Ok(()) };
        let parameters = json!({ "textDocument": { "uri": file.uri } });
        self.notify(method, parameters)
    }

    #[expect(clippy::needless_pass_by_value, reason = "the callers make the value for it")]
    fn notify(&mut self, method: &str, parameters: Value) -> io::Result<()> {
        self.write(json!({ "method": method, "params": parameters }))
    }

    fn write(&mut self, mut message: Value) -> io::Result<()> {
        message["jsonrpc"] = "2.0".into();
        let body = message.to_string();
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len())?;
        self.input.flush()
    }
}

fn receive(output: &mut impl BufRead) -> io::Result<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if output.read_line(&mut line)? == 0 {
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "it has ended"));
        }
        match line.trim().split_once(':') {
            Some((name, value)) if name.eq_ignore_ascii_case("content-length") => {
                length = value.trim().parse().ok();
            }
            Some(_) => {}
            None => break,
        }
    }
    let length = length.ok_or_else(|| io::Error::other("a message has no length"))?;
    let mut body = Vec::new();
    output.take(length).read_to_end(&mut body)?;
    serde_json::from_slice(&body).map_err(io::Error::other)
}

fn place(text: &Text, position: usize, utf16: bool) -> Value {
    let place = if utf16 { text.place_utf16(position) } else { text.place(position) };
    json!({ "line": place.line, "character": place.column })
}

/// The address of a file as language servers write it.
fn uri(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    let mut uri = String::from("file://");
    if !path.starts_with('/') {
        uri.push('/');
    }
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~:".contains(&byte) {
            uri.push(byte.into());
        } else {
            uri.push('%');
            uri.extend(
                [byte >> 4, byte & 15]
                    .map(|digit| char::from(b"0123456789ABCDEF"[usize::from(digit)])),
            );
        }
    }
    uri
}

fn path(uri: &str) -> Option<String> {
    let mut rest = uri.strip_prefix("file://")?.bytes();
    let mut bytes = Vec::new();
    while let Some(byte) = rest.next() {
        bytes.push(if byte == b'%' {
            let digits = [rest.next()?, rest.next()?];
            u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?
        } else {
            byte
        });
    }
    String::from_utf8(bytes).ok()
}

/// Whether an address means a file. Servers on Windows write the drive in small letters.
fn same(file: &Path, other: &str) -> bool {
    path(&uri(file)).is_some_and(|file| {
        if cfg!(windows) { file.eq_ignore_ascii_case(other) } else { file == other }
    })
}

/// Keeps Windows from opening a console for the program.
pub fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[cfg(test)]
mod tests {
    use text_editor_text::Edit;

    use super::*;

    const ID: FileId = FileId(3);

    /// Gives jobs to a client, and returns what it wrote and told.
    fn talk(jobs: Vec<Job>) -> (Vec<Value>, Vec<Event>) {
        let (sender, waiting) = channel();
        for job in jobs {
            sender.send(job).unwrap();
        }
        drop(sender);
        let (events, told) = channel();
        let tell = move |event| events.send(event).unwrap();
        let mut written = Vec::new();
        let mut client = Client::new(&mut written, "rust".into(), &tell);
        client.greet(Path::new("/work")).unwrap();
        client.work(&waiting).unwrap();
        drop(client);
        drop(tell);
        let mut written = written.as_slice();
        let messages = std::iter::from_fn(|| receive(&mut written).ok()).collect();
        (messages, told.iter().collect())
    }

    fn open(text: &str) -> Job {
        Job::Open(ID, "/work/a b.rs".into(), Text::from(text))
    }

    fn ready() -> Job {
        let capabilities = json!({ "positionEncoding": "utf-16" });
        Job::Heard(Ok(json!({ "id": 0, "result": { "capabilities": capabilities } })))
    }

    #[test]
    fn files_wait_for_the_answer_to_the_greeting() {
        let change = Change::new(vec![Edit::new(1..1, "x"), Edit::new(3..4, "")]).unwrap();
        let (messages, _) =
            talk(vec![open("🦀\nab"), Job::Edit(ID, change), ready(), Job::Save(ID)]);
        let methods: Vec<_> = messages.iter().map(|message| &message["method"]).collect();
        let expected = [
            "initialize",
            "initialized",
            "textDocument/didOpen",
            "textDocument/didChange",
            "textDocument/didSave",
        ];
        assert_eq!(methods, expected);
        assert_eq!(messages[2]["params"]["textDocument"]["uri"], "file:///work/a%20b.rs");
        let place = |line, character| json!({ "line": line, "character": character });
        let changes = json!([
            { "range": { "start": place(1, 1), "end": place(1, 2) }, "text": "" },
            { "range": { "start": place(0, 2), "end": place(0, 2) }, "text": "x" },
        ]);
        assert_eq!(messages[3]["params"]["contentChanges"], changes);
    }

    #[test]
    fn faults_belong_to_the_text_that_the_server_saw() {
        let change = Change::new(vec![Edit::new(0..0, "\n\n")]).unwrap();
        let place = |character| json!({ "line": 0, "character": character });
        let fault = |severity| {
            let range = json!({ "start": place(2), "end": place(3) });
            json!({ "range": range, "severity": severity, "message": "wrong" })
        };
        let parameters = json!({
            "uri": "file:///work/a%20b.rs",
            "version": 0,
            "diagnostics": [fault(1), fault(2), fault(4)],
        });
        let message = json!({ "method": "textDocument/publishDiagnostics", "params": parameters });
        let (_, events) =
            talk(vec![open("🦀b"), ready(), Job::Edit(ID, change), Job::Heard(Ok(message))]);
        let fault = |is_error| Fault { start: 1, end: 2, is_error, message: "wrong".into() };
        let faults = vec![fault(true), fault(false)];
        assert_eq!(events, [Event::Faults { file: ID, edits: 0, faults }]);
    }

    #[test]
    fn questions_of_the_server_get_an_answer() {
        let question = json!({ "id": 9, "method": "workspace/configuration",
            "params": { "items": [{}, {}] } });
        let other = json!({ "id": "a", "method": "window/showDocument" });
        let (messages, _) = talk(vec![ready(), Job::Heard(Ok(question)), Job::Heard(Ok(other))]);
        assert_eq!(messages[2]["result"], json!([null, null]));
        assert_eq!(messages[3]["error"]["code"], NOT_KNOWN);
    }

    #[test]
    fn a_server_that_is_missing_is_reported() {
        let (events, told) = channel();
        let missing = "text-editor-server-that-is-not-there".to_owned();
        let _server = Server::start(missing, "rust".into(), std::env::temp_dir(), move |event| {
            events.send(event).unwrap();
        });
        let Event::Notice(notice) = told.recv().unwrap() else { panic!("no notice") };
        assert!(notice.contains("does not run"), "{notice}");
    }
}
