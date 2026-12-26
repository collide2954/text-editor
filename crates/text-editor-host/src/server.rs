//! An LSP client that runs one language server.

mod actions;
mod address;
mod completion;
mod description;
mod imports;
mod markdown;
mod place;
mod signature;
mod snippet;
mod symbols;

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use text_editor_plugin::{Feature, ServerProgram};
use text_editor_protocol::{
    Action, ActionId, Answer, Event, Fault, FileChange, FileId, Problem, Reference, ServerId,
    ServerState, Spot, Symbol,
};
use text_editor_text::{Change, Edit, Side, Text};

use crate::environment::Environment;
use crate::files::{self, system};
use crate::later::Later;
use crate::outlet::{Outlet, Tell};
use address::uri;
use place::Unit;

/// Maximum number of versions kept of each document, for diagnostics that refer to an older one.
const OLD_VERSIONS: usize = 100;
/// Maximum number of completion lists kept for each file. A request can refer to the previous list
/// when the window has not received the newest one yet.
const LISTS: usize = 2;
/// Maximum time to wait for the rest of stderr after the server exits.
const LAST_WORDS: Duration = Duration::from_secs(1);
/// JSON-RPC error code `MethodNotFound`.
const NOT_KNOWN: i32 = -32601;
/// LSP error code `RequestCancelled`, for a request that the client canceled.
const TAKEN_BACK: i32 = -32800;
/// LSP error codes `ContentModified` and `ServerCancelled`, for a request that the server dropped.
const DROPPED: [i32; 2] = [-32801, -32802];

/// A message to the client thread, from the host or from the language server.
#[derive(Debug)]
pub enum Job {
    /// The last field is the number of edits already applied to the text, which is the version of
    /// the LSP document.
    Open(FileId, PathBuf, Text, u64),
    /// A file that is open in another server. This server reads it only from the disk.
    OpenElsewhere(FileId, PathBuf, Text),
    Edit(FileId, Change),
    /// The whole text after a number of edits.
    Replace(FileId, Text, u64),
    Save(FileId),
    Close(FileId),
    Ask(FileId, Question, Later),
    /// A message from the server, or the error that ended the connection.
    Heard(Result<Value, String>),
    Stop,
}

/// An LSP request about one file. An unnamed `usize` is a position, as a character offset.
#[derive(Debug)]
pub enum Question {
    Complete(usize),
    /// The additional edits of a completion, such as an import. Later edits are held back until the
    /// response, because the server discards its completion lists after each edit.
    Import {
        list: u64,
        entry: usize,
    },
    Define(usize),
    Describe(usize),
    Rename(usize, String),
    /// The code actions for a range.
    Actions(Range<usize>),
    Signature(usize),
    References(usize),
    SyntaxNodes(Vec<usize>),
    Symbols,
    /// The symbols of the project that match a query.
    ProjectSymbols(String),
    /// The edits of a code action from the last list.
    Act(ActionId),
    /// Organizes the imports, or requests formatting if they are already correct.
    Organize,
    Format,
}

impl Question {
    /// Timeout of the request. It is shorter for requests that hold back an edit or a save.
    const fn limit(&self) -> Duration {
        Duration::from_secs(match self {
            Self::Import { .. } | Self::Organize => 1,
            Self::Format => 2,
            _ => 30,
        })
    }

    /// Returns the feature that a server needs for the request.
    pub const fn feature(&self) -> Feature {
        match self {
            Self::Complete(_) | Self::Import { .. } | Self::Signature(_) => Feature::Completion,
            // A fix belongs to the server that reports the error.
            Self::Actions(_) | Self::Act(_) => Feature::Diagnostics,
            Self::Define(_)
            | Self::References(_)
            | Self::SyntaxNodes(_)
            | Self::Symbols
            | Self::ProjectSymbols(_) => Feature::Definition,
            Self::Describe(_) => Feature::Hover,
            Self::Rename(..) => Feature::Rename,
            Self::Organize | Self::Format => Feature::Format,
        }
    }

    /// Whether the response can contain positions in other files.
    const fn is_wide(&self) -> bool {
        matches!(
            self,
            Self::Define(_)
                | Self::References(_)
                | Self::ProjectSymbols(_)
                | Self::Rename(..)
                | Self::Act(_)
        )
    }
}

/// The parameters for the start of a language server.
#[derive(Clone, Debug)]
pub struct Start {
    pub id: ServerId,
    /// The index of the server in the manifest of its plugin.
    pub index: usize,
    pub server: ServerProgram,
    /// The path of the program, or its name if the system finds it in `PATH`.
    pub program: PathBuf,
    /// The project folder.
    pub root: PathBuf,
    pub environment: Option<Environment>,
}

/// A running language server. Dropping this value stops it.
pub struct Server {
    pub start: Start,
    jobs: Sender<Job>,
    outlet: Outlet,
    /// Receives the path of each file that a response refers to, unless it is open in this server.
    finds: Receiver<PathBuf>,
    found: BTreeSet<PathBuf>,
    has_ended: Arc<AtomicBool>,
}

impl Server {
    /// Starts the program in the project folder, on a separate thread.
    pub fn start(start: Start, tell: Tell) -> Self {
        let own_start = start.clone();
        let outlet = Outlet::new(tell);
        let own = outlet.clone();
        let tell = move |event| own.tell(event);
        let (jobs, waiting) = channel();
        let heard = jobs.clone();
        let (found, finds) = channel();
        let has_ended = Arc::new(AtomicBool::new(false));
        let ended = Arc::clone(&has_ended);
        thread::spawn(move || {
            let result = run(&own_start, heard, waiting, found, &tell);
            if let Err(End { was_ready, error }) = result {
                let Start { id, server, .. } = own_start;
                ended.store(was_ready, Ordering::Release);
                tell(Event::Notice(format!("{} is not running: {error}", server.program)));
                tell(Event::ServerState { server: id, state: ServerState::Ended });
            }
        });
        Self { start, jobs, outlet, finds, found: BTreeSet::new(), has_ended }
    }

    /// Whether the server ended unexpectedly after it was ready. A program that is missing or fails
    /// at its start does not count, because it would fail again.
    pub fn has_ended(&self) -> bool {
        self.has_ended.load(Ordering::Acquire)
    }

    /// Whether a response referred to this file, so that this server can handle it too. Returns
    /// `false` after the server exits.
    pub fn has_found(&mut self, path: &Path) -> bool {
        loop {
            match self.finds.try_recv() {
                Ok(path) => self.found.insert(path),
                Err(TryRecvError::Empty) => return self.found.contains(path),
                Err(TryRecvError::Disconnected) => return false,
            };
        }
    }

    pub fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    /// Drops all further events. The thread can still produce diagnostics before it exits.
    pub fn silence(&self) {
        self.outlet.close();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.send(Job::Stop);
    }
}

/// The unexpected end of a language server.
struct End {
    /// The server had responded to `initialize`.
    was_ready: bool,
    error: io::Error,
}

impl From<io::Error> for End {
    fn from(error: io::Error) -> Self {
        Self { was_ready: false, error }
    }
}

fn run(
    start: &Start,
    heard: Sender<Job>,
    jobs: Receiver<Job>,
    found: Sender<PathBuf>,
    tell: &impl Fn(Event),
) -> Result<(), End> {
    let mut command = Command::new(&start.program);
    command.args(&start.server.arguments).current_dir(&start.root);
    if let Some(environment) = &start.environment {
        environment.activate(&mut command);
    }
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = quiet(&mut command).spawn()?;
    let (Some(input), Some(output), Some(errors)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(io::Error::from(ErrorKind::BrokenPipe).into());
    };
    let complaint = last_complaint(errors);
    listen(output, heard);
    let mut client = Client::new(feed(input), start, found, tell);
    let result = client.greet().and_then(|()| client.work(jobs));
    let was_ready = client.state != ServerState::Starting;
    drop(client);
    let _ = child.kill();
    child.wait()?;
    result.map_err(|error| End { was_ready, error: complaint().map_or(error, io::Error::other) })
}

/// Reads the stderr of a server on a separate thread. After the server exits, the returned function
/// returns the last line.
fn last_complaint(errors: impl Read + Send + 'static) -> impl FnOnce() -> Option<String> {
    let last = Arc::new(Mutex::new(None));
    let (is_open, end) = channel::<()>();
    let newest = Arc::clone(&last);
    thread::spawn(move || {
        for complaint in complaints(errors) {
            *newest.lock().unwrap_or_else(PoisonError::into_inner) = Some(complaint);
        }
        drop(is_open);
    });
    move || {
        // A child process of the server can keep stderr open forever.
        let _ = end.recv_timeout(LAST_WORDS);
        last.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// Returns the non-empty lines of stderr. Invalid UTF-8 is replaced and does not stop the iterator,
/// because the server can fail when the pipe closes before all output is read.
fn complaints(errors: impl Read) -> impl Iterator<Item = String> {
    let lines = BufReader::new(errors).split(b'\n').map_while(Result::ok);
    let lines = lines.map(|line| String::from_utf8_lossy(&line).trim_end().to_owned());
    lines.filter(|line| !line.is_empty())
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

/// The stdin of a process. A separate thread writes to it, so that a slow process does not block
/// the client.
struct Pipe(Sender<Vec<u8>>);

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.send(bytes.to_owned()).map_err(|_| ErrorKind::BrokenPipe)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn feed(mut input: impl Write + Send + 'static) -> Pipe {
    let (sender, messages) = channel::<Vec<u8>>();
    thread::spawn(move || {
        messages.into_iter().try_for_each(|message| {
            input.write_all(&message)?;
            input.flush()
        })
    });
    Pipe(sender)
}

struct Open {
    uri: String,
    path: PathBuf,
    /// The last versions of the document, oldest first.
    versions: Vec<Version>,
    /// The last diagnostics of the server, for the version with this number of edits.
    reports: (u64, Vec<Report>),
}

struct Version {
    edits: u64,
    text: Text,
    /// The change of the version before to this one.
    change: Change,
}

/// A diagnostic as the server sent it, with its range in the text.
struct Report {
    value: Value,
    range: Option<Range<usize>>,
}

impl Open {
    fn new(uri: String, path: PathBuf, text: Text, edits: u64) -> Self {
        let first = Version { edits, text, change: Change::default() };
        Self { uri, path, versions: vec![first], reports: (0, Vec::new()) }
    }

    fn newest(&self) -> (u64, Text) {
        self.versions.last().map_or_default(|last| (last.edits, last.text.clone()))
    }

    /// Returns the last diagnostics with their ranges in the version with this number of edits, or
    /// nothing if a change since then is no longer known.
    fn reports_in(&self, edits: u64) -> Vec<Report> {
        let (from, reports) = &self.reports;
        let known = |edits| self.versions.iter().position(|version| version.edits == edits);
        let (Some(from), Some(to)) = (known(*from), known(edits)) else { return Vec::new() };
        let later = self.versions.get(from + 1..=to).unwrap_or_default();
        let moved = |range: &Range<usize>| {
            let one = |position, side| {
                later.iter().fold(position, |position, version| version.change.map(position, side))
            };
            let start = one(range.start, Side::After);
            start..one(range.end, Side::Before).max(start)
        };
        let report = |Report { value, range }: &Report| Report {
            value: value.clone(),
            range: range.as_ref().map(moved),
        };
        reports.iter().map(report).collect()
    }
}

/// Whether the server sent exactly these diagnostics of a source before.
fn is_repeated(source: &Value, new: &[&Value], old: &[Report]) -> bool {
    let new = new.iter().filter(|new| new["source"] == *source);
    let old = old.iter().filter(|old| old.value["source"] == *source);
    new.clone().count() == old.clone().count()
        && new.clone().all(|new| old.clone().any(|old| old.value == **new))
}

/// The LSP items of a completion list that was sent to the window.
struct List {
    number: u64,
    edits: u64,
    position: usize,
    items: Vec<Value>,
}

/// The LSP items of the last list of code actions that was sent to the window. Every edit removes
/// it, because the items refer to the text before the edit.
struct Actions {
    number: u64,
    file: FileId,
    items: Vec<Value>,
}

/// The files of a response by their LSP address. Each has its path, the text that the server has, the
/// changes that it has not received, and the text with these changes.
type Files<'a> = BTreeMap<&'a str, (String, Text, Change, Text)>;

/// A pending request.
struct Waiting {
    file: FileId,
    question: Question,
    /// The item of an older completion list, to be found again in a list for the current text.
    sought: Option<Value>,
    later: Later,
    until: Instant,
}

impl Waiting {
    fn needs(&self, file: FileId) -> bool {
        self.file == file || self.question.is_wide()
    }
}

/// The server capabilities from the `initialize` response.
#[derive(Clone, Copy, Debug, Default)]
struct Abilities {
    /// The server supports `completionItem/resolve`.
    more: bool,
    /// The server supports the code action `source.organizeImports`.
    imports: bool,
    /// The server supports `codeAction/resolve`.
    resolves_actions: bool,
}

struct Client<'a, Input, Tell> {
    input: Input,
    start: &'a Start,
    found: Sender<PathBuf>,
    tell: &'a Tell,
    files: BTreeMap<FileId, Open>,
    /// The files that are open in other servers, with their current text.
    others: BTreeMap<FileId, (PathBuf, Text)>,
    unit: Unit,
    waiting: BTreeMap<u64, Waiting>,
    lists: BTreeMap<FileId, Vec<List>>,
    actions: Option<Actions>,
    /// The ID of the last request. `initialize` has the ID 0.
    last: u64,
    /// The server does not accept messages while it is starting. While it is loading the project,
    /// its results are incomplete.
    state: ServerState,
    has: Abilities,
    /// The last problem in the server status, or an empty string.
    trouble: String,
}

impl<'a, Input: Write, Tell: Fn(Event)> Client<'a, Input, Tell> {
    const fn new(input: Input, start: &'a Start, found: Sender<PathBuf>, tell: &'a Tell) -> Self {
        Self {
            input,
            start,
            found,
            tell,
            files: BTreeMap::new(),
            others: BTreeMap::new(),
            unit: Unit::Utf16,
            waiting: BTreeMap::new(),
            lists: BTreeMap::new(),
            actions: None,
            last: 0,
            state: ServerState::Starting,
            has: Abilities { more: false, imports: false, resolves_actions: false },
            trouble: String::new(),
        }
    }

    fn greet(&mut self) -> io::Result<()> {
        let root = uri(&self.start.root);
        let parameters = json!({
            "processId": std::process::id(),
            "clientInfo": { "name": "text-editor" },
            "rootUri": root,
            "workspaceFolders": [{ "uri": root, "name": "project" }],
            "initializationOptions": self.start.server.options,
            "capabilities": {
                // With these capabilities, the server lists the file operations of a rename, so
                // that `changes` can refuse them.
                "workspace": { "workspaceEdit": {
                    "documentChanges": true,
                    "resourceOperations": ["create", "rename", "delete"],
                } },
                "general": { "positionEncodings": ["utf-32", "utf-16"] },
                "textDocument": {
                    "synchronization": { "didSave": true },
                    "publishDiagnostics": { "versionSupport": true },
                    "completion": { "completionItem": {
                        "snippetSupport": true,
                        "insertReplaceSupport": true,
                        "labelDetailsSupport": true,
                        "preselectSupport": true,
                        "resolveSupport": { "properties": ["additionalTextEdits", "documentation"] },
                    } },
                    "definition": { "linkSupport": true },
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "codeAction": actions::support(),
                    "signatureHelp": signature::support(),
                    "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                },
                "experimental": { "serverStatusNotification": true },
            },
        });
        self.write(json!({ "id": 0, "method": "initialize", "params": parameters }))
    }

    fn work(&mut self, jobs: Receiver<Job>) -> io::Result<()> {
        let result = self.take_jobs(jobs);
        if result.is_err() {
            // The server can no longer clear its diagnostics itself.
            for (id, file) in &self.files {
                let edits = file.newest().0;
                let index = self.start.index;
                (self.tell)(Event::Faults { file: *id, index, edits, faults: Vec::new() });
            }
        }
        result
    }

    #[expect(clippy::needless_pass_by_value, reason = "dropping it answers the queued requests")]
    fn take_jobs(&mut self, jobs: Receiver<Job>) -> io::Result<()> {
        let mut held = VecDeque::new();
        loop {
            self.give_up()?;
            while self.takes_jobs()
                && let Some(job) = held.pop_front()
            {
                self.pass(job)?;
            }
            let until = self.waiting.values().map(|waiting| waiting.until).min();
            let job = match until {
                Some(until) => jobs.recv_timeout(until.saturating_duration_since(Instant::now())),
                None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match job {
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) | Ok(Job::Stop) => return Ok(()),
                Ok(Job::Heard(message)) => self.hear(&message.map_err(io::Error::other)?)?,
                // Dropping the request answers it with `Problem::NoServer`.
                Ok(Job::Ask(..)) if self.state == ServerState::Starting => {}
                Ok(job) => held.push_back(job),
            }
        }
    }

    fn takes_jobs(&self) -> bool {
        let mut questions = self.waiting.values().map(|waiting| &waiting.question);
        self.state != ServerState::Starting
            && !questions.any(|question| matches!(question, Question::Import { .. }))
    }

    fn pass(&mut self, job: Job) -> io::Result<()> {
        match job {
            Job::Open(id, path, text, edits) => {
                let uri = uri(&path);
                let document = json!({
                    "uri": uri,
                    "languageId": self.start.server.language,
                    "version": edits,
                    "text": text.to_string(),
                });
                self.files.insert(id, Open::new(uri, path, text, edits));
                self.notify("textDocument/didOpen", json!({ "textDocument": document }))
            }
            Job::OpenElsewhere(id, path, text) => {
                self.others.insert(id, (path, text));
                Ok(())
            }
            Job::Edit(id, change) => {
                self.actions = None;
                if let Some((_, text)) = self.others.get_mut(&id) {
                    change.apply(text).map_err(io::Error::other)?;
                    return self.drop_questions(&Problem::Outdated, |waiting| waiting.needs(id));
                }
                let Some(file) = self.files.get_mut(&id) else { return Ok(()) };
                let (edits, mut text) = file.newest();
                let place = |position| self.unit.write(&text, position);
                // Last edit first, so that no edit shifts the positions of the next one.
                let changes = change.edits().iter().rev().map(|edit| {
                    let (start, end) = (place(edit.range.start), place(edit.range.end));
                    json!({ "range": { "start": start, "end": end }, "text": edit.text })
                });
                let changes: Vec<_> = changes.collect();
                change.apply(&mut text).map_err(io::Error::other)?;
                for list in self.lists.get_mut(&id).into_iter().flatten() {
                    list.position = change.map(list.position, Side::After);
                }
                file.versions.push(Version { edits: edits + 1, text, change });
                if file.versions.len() > OLD_VERSIONS {
                    file.versions.remove(0);
                }
                let document = json!({ "uri": file.uri, "version": edits + 1 });
                let parameters = json!({ "textDocument": document, "contentChanges": changes });
                self.notify("textDocument/didChange", parameters)?;
                self.drop_questions(&Problem::Outdated, |waiting| waiting.needs(id))
            }
            Job::Replace(id, text, edits) => self.replace(id, text, edits),
            Job::Save(id) => self.name("textDocument/didSave", id),
            Job::Close(id) => {
                self.name("textDocument/didClose", id)?;
                self.actions = None;
                self.files.remove(&id);
                self.others.remove(&id);
                self.lists.remove(&id);
                self.drop_questions(&Problem::Outdated, |waiting| waiting.needs(id))
            }
            Job::Ask(id, question, later) => self.ask(id, question, later),
            Job::Heard(_) | Job::Stop => Ok(()),
        }
    }

    fn replace(&mut self, id: FileId, text: Text, edits: u64) -> io::Result<()> {
        self.lists.remove(&id);
        self.actions = None;
        if let Some((_, old)) = self.others.get_mut(&id) {
            *old = text;
        } else if let Some(file) = self.files.get_mut(&id) {
            let document = json!({ "uri": file.uri, "version": edits });
            let changes = json!([{ "text": text.to_string() }]);
            // The older versions have other numbers than in the window.
            file.versions = vec![Version { edits, text, change: Change::default() }];
            file.reports = (edits, Vec::new());
            let parameters = json!({ "textDocument": document, "contentChanges": changes });
            self.notify("textDocument/didChange", parameters)?;
        }
        self.drop_questions(&Problem::Outdated, |waiting| waiting.needs(id))
    }

    fn ask(&mut self, id: FileId, question: Question, later: Later) -> io::Result<()> {
        if matches!(question, Question::Actions(_) | Question::ProjectSymbols(_)) {
            // The window shows only the newest list. A late response to an older request for actions
            // would replace it, and a search sends a request for each character of the query.
            let kind = std::mem::discriminant(&question);
            self.drop_questions(&Problem::Outdated, |waiting| {
                std::mem::discriminant(&waiting.question) == kind
            })?;
        }
        let Some(file) = self.files.get(&id) else { return Ok(()) };
        let (_, text) = file.newest();
        let document = json!({ "uri": file.uri });
        let at = |position: &usize| json!({ "textDocument": document, "position": self.unit.write(&text, *position) });
        let (method, parameters) = match &question {
            Question::Import { list, entry } => return self.import(id, *list, *entry, later),
            Question::Complete(position) => ("textDocument/completion", at(position)),
            Question::Define(position) => ("textDocument/definition", at(position)),
            Question::Describe(position) => ("textDocument/hover", at(position)),
            Question::Signature(position) => ("textDocument/signatureHelp", at(position)),
            Question::SyntaxNodes(positions) => {
                let place = |position: &usize| self.unit.write(&text, *position);
                let positions: Vec<_> = positions.iter().map(place).collect();
                (
                    "textDocument/selectionRange",
                    json!({ "textDocument": document, "positions": positions }),
                )
            }
            Question::Symbols => {
                ("textDocument/documentSymbol", json!({ "textDocument": document }))
            }
            Question::ProjectSymbols(query) => ("workspace/symbol", symbols::search(query)),
            Question::References(position) => {
                let mut parameters = at(position);
                parameters["context"] = json!({ "includeDeclaration": true });
                ("textDocument/references", parameters)
            }
            // While the project loads, a rename can miss files. The user cannot see that, and an
            // incomplete rename breaks the program.
            Question::Rename(..) if self.state == ServerState::Loading => return Ok(()),
            Question::Rename(position, name) => {
                let mut parameters = at(position);
                parameters["newName"] = name.as_str().into();
                ("textDocument/rename", parameters)
            }
            Question::Actions(range) => {
                let place = |position| self.unit.write(&text, position);
                let context =
                    json!({ "diagnostics": Self::reports(file, range), "triggerKind": 1 });
                let range = json!({ "start": place(range.start), "end": place(range.end) });
                (
                    "textDocument/codeAction",
                    json!({ "textDocument": document, "range": range, "context": context }),
                )
            }
            Question::Act(action) => return self.act(id, *action, later),
            Question::Organize if !self.has.imports => {
                return self.ask(id, Question::Format, later);
            }
            Question::Organize => {
                let range = json!({ "start": self.unit.write(&text, 0),
                    "end": self.unit.write(&text, text.len()) });
                let context = imports::context();
                (
                    "textDocument/codeAction",
                    json!({ "textDocument": document, "range": range, "context": context }),
                )
            }
            Question::Format => {
                let options = json!({ "tabSize": 4, "insertSpaces": true });
                ("textDocument/formatting", json!({ "textDocument": document, "options": options }))
            }
        };
        let until = later.asked + question.limit();
        let waiting = Waiting { file: id, question, sought: None, later, until };
        self.request(method, &parameters, waiting)
    }

    fn request(&mut self, method: &str, parameters: &Value, waiting: Waiting) -> io::Result<()> {
        self.last += 1;
        self.waiting.insert(self.last, waiting);
        self.write(json!({ "id": self.last, "method": method, "params": parameters }))
    }

    /// Requests the additional edits of a completion. If the text has changed since the list, this
    /// first requests a new list, to find the same item in it.
    fn import(&mut self, id: FileId, number: u64, entry: usize, later: Later) -> io::Result<()> {
        let Some(file) = self.files.get(&id) else { return Ok(()) };
        let (edits, text) = file.newest();
        let list = self.lists.get(&id).into_iter().flatten().find(|list| list.number == number);
        let found = list.and_then(|list| Some((list, list.items.get(entry)?.clone())));
        let Some((list, item)) = found else {
            later.answer(Err(Problem::Outdated));
            return Ok(());
        };
        let question = Question::Import { list: number, entry };
        let until = later.asked + question.limit();
        let mut waiting = Waiting { file: id, question, sought: None, later, until };
        if list.edits == edits {
            return self.resolve(&item, waiting);
        }
        let position = self.unit.write(&text, place::name(&text, list.position).end);
        let parameters = json!({ "textDocument": { "uri": file.uri }, "position": position });
        waiting.sought = Some(item);
        self.request("textDocument/completion", &parameters, waiting)
    }

    /// Returns the diagnostics of the current text that touch a range.
    fn reports(file: &Open, range: &Range<usize>) -> Vec<Value> {
        let touches = |Report { range: own, .. }: &Report| {
            own.as_ref().is_some_and(|own| own.start <= range.end && range.start <= own.end)
        };
        let reports = file.reports_in(file.newest().0).into_iter();
        reports.filter(touches).map(|report| report.value).collect()
    }

    /// Requests the edits of a code action, unless the list already had them.
    fn act(&mut self, id: FileId, action: ActionId, later: Later) -> io::Result<()> {
        let is_same = |list: &&Actions| (list.number, list.file) == (action.list, id);
        let list = self.actions.as_ref().filter(is_same);
        let Some(item) = list.and_then(|list| list.items.get(action.entry)).cloned() else {
            later.answer(Err(Problem::Outdated));
            return Ok(());
        };
        let question = Question::Act(action);
        let until = later.asked + question.limit();
        let waiting = Waiting { file: id, question, sought: None, later, until };
        if self.has.resolves_actions && !item["edit"].is_object() {
            return self.request("codeAction/resolve", &item, waiting);
        }
        let result = self.read(0, &waiting, &item);
        waiting.later.answer(result);
        Ok(())
    }

    fn resolve(&mut self, item: &Value, waiting: Waiting) -> io::Result<()> {
        if self.has.more {
            return self.request("completionItem/resolve", item, waiting);
        }
        let result = self.read(0, &waiting, item);
        waiting.later.answer(result);
        Ok(())
    }

    /// Cancels the requests that have timed out. After an `Organize`, it requests `Format` instead.
    fn give_up(&mut self) -> io::Result<()> {
        let now = Instant::now();
        let is_late = |waiting: &Waiting| {
            matches!(waiting.question, Question::Organize) && waiting.until <= now
        };
        let late = self.waiting.extract_if(.., |_, waiting| is_late(waiting));
        for (id, waiting) in late.collect::<Vec<_>>() {
            self.notify("$/cancelRequest", json!({ "id": id }))?;
            self.ask(waiting.file, Question::Format, waiting.later)?;
        }
        self.drop_questions(&Problem::Outdated, |waiting| waiting.until <= now)
    }

    /// Cancels the matching requests and answers them with `problem`. This is necessary after an
    /// edit, because a response could refer to the text before or after it.
    fn drop_questions(
        &mut self,
        problem: &Problem,
        which: impl Fn(&Waiting) -> bool,
    ) -> io::Result<()> {
        let dropped = self.waiting.extract_if(.., |_, waiting| which(waiting));
        for (id, waiting) in dropped.collect::<Vec<_>>() {
            waiting.later.answer(Err(problem.clone()));
            self.notify("$/cancelRequest", json!({ "id": id }))?;
        }
        Ok(())
    }

    fn take_answer(&mut self, message: &Value) -> io::Result<()> {
        let id = message["id"].as_u64();
        if id == Some(0) && self.state == ServerState::Starting {
            let capabilities = &message["result"]["capabilities"];
            if capabilities["positionEncoding"] == "utf-32" {
                self.unit = Unit::Character;
            }
            self.has = Abilities {
                more: capabilities["completionProvider"]["resolveProvider"] == true,
                imports: imports::has(capabilities),
                resolves_actions: actions::can_resolve(capabilities),
            };
            self.change_state(ServerState::Ready);
            return self.notify("initialized", json!({}));
        }
        let waiting = id.and_then(|id| Some((id, self.waiting.remove(&id)?)));
        let Some((id, mut waiting)) = waiting else { return Ok(()) };
        if let Some(sought) = waiting.sought.take() {
            let items = completion::items(&message["result"]);
            if let Some(item) = items.into_iter().find(|item| completion::same(item, &sought)) {
                return self.resolve(item, waiting);
            }
            waiting.later.answer(Err(Problem::Outdated));
            return Ok(());
        }
        // The text is unchanged, because an edit cancels the request. So the server has loaded more
        // of the project in the meantime, and the same request can succeed now.
        if is_dropped(&message["error"])
            && self.state != ServerState::Loading
            && !matches!(waiting.question, Question::Import { .. })
        {
            return self.ask(waiting.file, waiting.question, waiting.later);
        }
        if matches!(waiting.question, Question::Organize) {
            return match self.organized(waiting.file, &message["result"]) {
                Some(change) => {
                    waiting.later.answer(Ok(Answer::Imports(change)));
                    Ok(())
                }
                None => self.ask(waiting.file, Question::Format, waiting.later),
            };
        }
        let result = match &message["error"] {
            Value::Null => self.read(id, &waiting, &message["result"]),
            error => Err(problem(error)),
        };
        let result = if self.state == ServerState::Loading && has_nothing(&result) {
            Err(Problem::NoServer)
        } else {
            result
        };
        waiting.later.answer(result);
        Ok(())
    }

    /// Converts the result of a request to the answer for the window.
    fn read(&mut self, id: u64, waiting: &Waiting, result: &Value) -> Result<Answer, Problem> {
        let file = self.files.get(&waiting.file).ok_or(Problem::UnknownFile)?;
        let (edits, text) = file.newest();
        match &waiting.question {
            Question::Complete(position) => {
                let entries = completion::entries(result, &text, *position, self.unit);
                let (entries, items) = entries.into_iter().unzip();
                let lists = self.lists.entry(waiting.file).or_default();
                lists.push(List { number: id, edits, position: *position, items });
                lists.sort_by_key(|list| list.number);
                lists.drain(..lists.len().saturating_sub(LISTS));
                Ok(Answer::Entries { list: id, entries })
            }
            Question::Import { .. } => {
                self.unit.change(&text, &result["additionalTextEdits"]).map(Answer::Change)
            }
            Question::Define(_) => self.spots(result),
            Question::Describe(position) => {
                let name = text.slice(place::name(&text, *position));
                let (title, text) = description::describe(&result["contents"], &name);
                Ok(Answer::Description { title, text })
            }
            Question::Rename(..) => self.changes(result).map(Answer::Changes),
            Question::Signature(_) => Ok(Answer::Signature(signature::read(result))),
            Question::References(_) => self.references(result).map(Answer::References),
            Question::Symbols => {
                Ok(self.symbols(symbols::of_file(result, &file.path, &text, self.unit)))
            }
            Question::ProjectSymbols(query) => Ok(self.symbols(self.matches(result, query))),
            Question::SyntaxNodes(_) => {
                let nodes = result.as_array().into_iter().flatten().map(|node| {
                    let nodes = std::iter::successors(Some(node), |node| node.get("parent"));
                    let mut ranges: Vec<_> =
                        nodes.filter_map(|node| self.unit.range(&text, &node["range"])).collect();
                    ranges.dedup();
                    ranges
                });
                Ok(Answer::SyntaxNodes(nodes.collect()))
            }
            Question::Actions(_) => {
                let actions = actions::read(result, self.has.resolves_actions);
                let actions =
                    actions.into_iter().enumerate().map(|(entry, (title, kind, item))| {
                        let id = ActionId { server: self.start.index, list: id, entry };
                        (Action { id, title, kind }, item)
                    });
                let (actions, items) = actions.unzip();
                self.actions = Some(Actions { number: id, file: waiting.file, items });
                Ok(Answer::Actions(actions))
            }
            Question::Act(_) if !result["edit"].is_object() => {
                let reason = "This action runs a command of the server, which is not supported yet";
                Err(Problem::System(reason.into()))
            }
            Question::Act(_) => self.changes(&result["edit"]).map(Answer::Changes),
            Question::Organize | Question::Format => {
                self.unit.change(&text, result).map(Answer::Change)
            }
        }
    }

    /// Converts the result of a definition request: a `Location`, or a list of `Location` or
    /// `LocationLink`. In a link, `targetSelectionRange` is the range of the name.
    fn spots(&self, result: &Value) -> Result<Answer, Problem> {
        let mut spots = Vec::new();
        let places = result.as_array().map_or(std::slice::from_ref(result), Vec::as_slice);
        for place in places {
            let (uri, range) = match &place["targetUri"] {
                Value::Null => (&place["uri"], &place["range"]),
                uri => (uri, &place["targetSelectionRange"]),
            };
            let Some(path) = uri.as_str().and_then(address::file) else { continue };
            let (path, text, unsaved) = self.text_of(&path)?;
            let Some(position) = self.unit.read(&text, &range["start"]) else { continue };
            let is_new = |edit: &Edit| edit.range.start < position && position < edit.range.end;
            if unsaved.edits().iter().any(is_new) {
                return Err(not_saved(&path));
            }
            let position = unsaved.map(position, Side::After);
            let spot = Spot { path, position };
            if !spots.contains(&spot) {
                spots.push(spot);
            }
        }
        Ok(Answer::Spots(spots))
    }

    /// Converts the result of a request for references. A file can contain many of them, so its text
    /// is read only once.
    fn references(&self, result: &Value) -> Result<Vec<Reference>, Problem> {
        let mut files = Files::new();
        let places = result.as_array().into_iter().flatten();
        places.filter_map(|place| self.place(&mut files, place).transpose()).collect()
    }

    /// Returns the start of an LSP `Location` with its line, or `None` if the location is invalid.
    fn place<'v>(
        &self,
        files: &mut Files<'v>,
        place: &'v Value,
    ) -> Result<Option<Reference>, Problem> {
        let Some(uri) = place["uri"].as_str() else { return Ok(None) };
        let Some(own) = address::file(uri) else { return Ok(None) };
        let (path, text, unsaved, newest) = match files.entry(uri) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let (path, text, unsaved) = self.text_of(&own)?;
                let mut newest = text.clone();
                unsaved.apply(&mut newest).map_err(|_| Problem::BadChange)?;
                entry.insert((path, text, unsaved, newest))
            }
        };
        let start = self.unit.read(text, &place["range"]["start"]);
        let Some(position) = start else { return Ok(None) };
        let is_new = |edit: &Edit| edit.range.start < position && position < edit.range.end;
        if unsaved.edits().iter().any(is_new) {
            return Err(not_saved(path));
        }
        let position = unsaved.map(position, Side::After);
        let line = newest.place(position).line;
        let text = newest.line(line).unwrap_or_default().trim().to_owned();
        Ok(Some(Reference { spot: Spot { path: path.clone(), position }, line, text }))
    }

    fn symbols(&self, symbols: Vec<Symbol>) -> Answer {
        Answer::Symbols { root: self.start.root.to_string_lossy().into_owned(), symbols }
    }

    /// Returns the change that corrects the imports of a file, or `None` if there is none.
    fn organized(&self, id: FileId, result: &Value) -> Option<Change> {
        let changes = self.changes(imports::edits(result)?).ok()?;
        let own = self.files.get(&id)?.path.to_string_lossy();
        let is_own = |file: &FileChange| file.path == own && !file.change.is_empty();
        changes.into_iter().find(is_own).map(|file| file.change)
    }

    /// Converts a `WorkspaceEdit`. Its edits are in the list `documentChanges`, or in the older map
    /// `changes`.
    fn changes(&self, result: &Value) -> Result<Vec<FileChange>, Problem> {
        let mut files = Vec::new();
        for change in result["documentChanges"].as_array().into_iter().flatten() {
            if change["kind"].is_string() {
                let reason = "This change needs a file operation, which is not supported yet";
                return Err(Problem::System(reason.into()));
            }
            files.push((change["textDocument"]["uri"].as_str(), &change["edits"]));
        }
        if result["documentChanges"].is_null() {
            let changes = result["changes"].as_object().into_iter().flatten();
            files.extend(changes.map(|(uri, edits)| (Some(uri.as_str()), edits)));
        }
        let mut all = BTreeMap::<_, Vec<_>>::new();
        for (uri, edits) in files {
            let path = uri.and_then(address::file).ok_or(Problem::BadChange)?;
            let (path, text, unsaved) = self.text_of(&path)?;
            if !unsaved.is_empty() {
                return Err(not_saved(&path));
            }
            all.entry(path).or_default().extend(self.unit.edits(&text, edits)?);
        }
        let changes = all.into_iter().map(|(path, edits)| {
            let change = Change::new(edits).map_err(|_| Problem::BadChange)?;
            Ok(FileChange { path, change })
        });
        changes.collect()
    }

    /// Returns the path of a file as the window uses it, the text that this server has, and the
    /// unsaved changes that this server has not received.
    fn text_of(&self, path: &Path) -> Result<(String, Text, Change), Problem> {
        let open = |path: &Path| {
            let file = self.files.values().find(|file| address::same(&file.path, path))?;
            Some((file.path.to_string_lossy().into_owned(), file.newest().1, Change::default()))
        };
        if let Some(found) = open(path) {
            return Ok(found);
        }
        let path = dunce::canonicalize(path).map_err(system)?;
        if let Some(found) = open(&path) {
            return Ok(found);
        }
        let text = files::read(&path)?.text;
        let _ = self.found.send(path.clone());
        let other = self.others.values().find(|(other, _)| address::same(other, &path));
        let unsaved = other.map(|(_, newest)| place::difference(&text, newest));
        Ok((path.to_string_lossy().into_owned(), text, unsaved.unwrap_or_default()))
    }

    fn hear(&mut self, message: &Value) -> io::Result<()> {
        let parameters = &message["params"];
        match (message["method"].as_str(), message.get("id")) {
            (None, Some(_)) => return self.take_answer(message),
            (Some("textDocument/publishDiagnostics"), _) => self.faults(parameters),
            (Some("experimental/serverStatus"), _) => {
                self.note_trouble(parameters);
                let is_loading = parameters["quiescent"] == false;
                self.change_state(if is_loading {
                    ServerState::Loading
                } else {
                    ServerState::Ready
                });
                if is_loading {
                    let is_rename =
                        |waiting: &Waiting| matches!(waiting.question, Question::Rename(..));
                    return self.drop_questions(&Problem::NoServer, is_rename);
                }
            }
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

    fn change_state(&mut self, state: ServerState) {
        if self.state != state {
            self.state = state;
            (self.tell)(Event::ServerState { server: self.start.id, state });
        }
    }

    /// Sends a notice for each new problem in the server status, because the results of the server
    /// are then incomplete. A repeated status is ignored.
    fn note_trouble(&mut self, status: &Value) {
        let message = if status["health"] == "ok" { None } else { status["message"].as_str() };
        let trouble = message.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
        if trouble != self.trouble && !trouble.is_empty() {
            (self.tell)(Event::Notice(format!(
                "The language server reported a problem: {trouble}"
            )));
        }
        self.trouble = trouble;
    }

    fn faults(&mut self, parameters: &Value) {
        let Start { index, server, .. } = self.start;
        if !server.features.contains(&Feature::Diagnostics) {
            return;
        }
        let Some(path) = parameters["uri"].as_str().and_then(address::file) else { return };
        let mut files = self.files.iter_mut();
        let Some((id, file)) = files.find(|(_, file)| address::same(&file.path, &path)) else {
            return;
        };
        let version = parameters["version"].as_u64();
        let known = file.versions.iter().find(|known| Some(known.edits) == version);
        let known = known.map(|known| (known.edits, known.text.clone()));
        let (edits, text) = known.unwrap_or_else(|| file.newest());
        let new: Vec<_> = parameters["diagnostics"].as_array().into_iter().flatten().collect();
        // After an edit, a server can send the results of its last check again with the positions
        // that they had in the saved file.
        let old = file.reports_in(edits);
        let reports = new.iter().map(|value| {
            let same = old.iter().find(|old| old.value == **value);
            let range = match same.filter(|_| is_repeated(&value["source"], &new, &old)) {
                Some(same) => same.range.clone(),
                None => self.unit.range(&text, &value["range"]),
            };
            Report { value: (*value).clone(), range }
        });
        let reports: Vec<_> = reports.collect();
        let faults = reports.iter().filter_map(|Report { value, range }| {
            let range = range.clone().filter(|_| value["severity"].as_u64().unwrap_or(1) <= 2)?;
            Some(Fault {
                start: range.start,
                end: range.end,
                is_error: value["severity"] != 2,
                message: value["message"].as_str()?.to_owned(),
            })
        });
        let faults = faults.collect();
        file.reports = (edits, reports);
        (self.tell)(Event::Faults { file: *id, index: *index, edits, faults });
    }

    fn name(&mut self, method: &str, file: FileId) -> io::Result<()> {
        let Some(file) = self.files.get(&file) else { return Ok(()) };
        let parameters = json!({ "textDocument": { "uri": file.uri } });
        self.notify(method, parameters)
    }

    #[expect(clippy::needless_pass_by_value, reason = "the callers create the value for this call")]
    fn notify(&mut self, method: &str, parameters: Value) -> io::Result<()> {
        self.write(json!({ "method": method, "params": parameters }))
    }

    fn write(&mut self, mut message: Value) -> io::Result<()> {
        message["jsonrpc"] = "2.0".into();
        let body = message.to_string();
        let message = format!("Content-Length: {}\r\n\r\n{body}", body.len());
        self.input.write_all(message.as_bytes())?;
        self.input.flush()
    }
}

fn is_dropped(error: &Value) -> bool {
    DROPPED.iter().any(|&code| error["code"] == code)
}

fn problem(error: &Value) -> Problem {
    if error["code"] == TAKEN_BACK || is_dropped(error) {
        return Problem::Outdated;
    }
    Problem::System(error["message"].as_str().unwrap_or("The language server failed").to_owned())
}

fn not_saved(path: &str) -> Problem {
    Problem::System(format!("Save {path} first, because the language server reads it from disk"))
}

fn has_nothing(result: &Result<Answer, Problem>) -> bool {
    match result {
        Ok(Answer::Entries { entries, .. }) => entries.is_empty(),
        Ok(Answer::Description { title, .. }) => title.is_empty(),
        Ok(Answer::Spots(spots)) => spots.is_empty(),
        Ok(Answer::References(found)) => found.is_empty(),
        Ok(Answer::Symbols { symbols, .. }) => symbols.is_empty(),
        Ok(Answer::Changes(changes)) => changes.is_empty(),
        Ok(Answer::Actions(actions)) => actions.is_empty(),
        Ok(Answer::Signature(signature)) => signature.is_none(),
        Err(problem) => *problem == Problem::Outdated,
        Ok(_) => false,
    }
}

fn receive(output: &mut impl BufRead) -> io::Result<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if output.read_line(&mut line)? == 0 {
            return Err(io::Error::new(
                ErrorKind::UnexpectedEof,
                "it exited without an error message",
            ));
        }
        match line.trim().split_once(':') {
            Some((name, value)) if name.eq_ignore_ascii_case("content-length") => {
                length = value.trim().parse().ok();
            }
            Some(_) => {}
            None => break,
        }
    }
    let length = length.ok_or_else(|| io::Error::other("a message lacks Content-Length"))?;
    let mut body = Vec::new();
    output.take(length).read_to_end(&mut body)?;
    serde_json::from_slice(&body).map_err(io::Error::other)
}

/// Prevents Windows from opening a console window for the process.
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
    use std::env;

    use text_editor_plugin::Manifest;
    use text_editor_protocol::{ActionKind, FromHost, Passage, Reply, Signature};

    use super::*;

    const ID: FileId = FileId(3);
    const SERVER: ServerId = ServerId(5);

    /// Gives jobs to a client, and returns what it wrote and told, without the states.
    fn talk(jobs: Vec<Job>) -> (Vec<Value>, Vec<Event>) {
        let (messages, mut events) = talk_with_states(jobs);
        events.retain(|event| !matches!(event, Event::ServerState { .. }));
        (messages, events)
    }

    fn talk_with_states(jobs: Vec<Job>) -> (Vec<Value>, Vec<Event>) {
        talk_as(&start("server"), jobs)
    }

    fn talk_as(start: &Start, jobs: Vec<Job>) -> (Vec<Value>, Vec<Event>) {
        let (sender, waiting) = channel();
        for job in jobs {
            sender.send(job).unwrap();
        }
        drop(sender);
        let (events, told) = channel();
        let tell = move |event| events.send(event).unwrap();
        let mut written = Vec::new();
        let mut client = Client::new(&mut written, start, channel().0, &tell);
        client.greet().unwrap();
        client.work(waiting).unwrap();
        drop(client);
        drop(tell);
        let mut written = written.as_slice();
        let messages = std::iter::from_fn(|| receive(&mut written).ok()).collect();
        (messages, told.iter().collect())
    }

    fn open(text: &str) -> Job {
        Job::Open(ID, "/work/a b.rs".into(), Text::from(text), 0)
    }

    /// The start of a server with all features.
    fn start(program: &str) -> Start {
        let manifest = "id = 'a'\nname = 'A'\nversion = '1.0.0'\ninterface = '1'\n\
                        [server]\nprogram = 'server'\nlanguage = 'rust'\n";
        let server = Manifest::read(manifest).unwrap().servers.remove(0);
        let server = ServerProgram { program: program.into(), ..server };
        let (program, root) = (program.into(), "/work".into());
        Start { id: SERVER, index: 0, server, program, root, environment: None }
    }

    fn ready() -> Job {
        let capabilities = json!({ "positionEncoding": "utf-16",
            "completionProvider": { "resolveProvider": true } });
        Job::Heard(Ok(json!({ "id": 0, "result": { "capabilities": capabilities } })))
    }

    #[test]
    fn complaints_can_have_strange_bytes() {
        let complaints: Vec<_> = complaints(&b"a\xff\r\n \nwhy\n"[..]).collect();
        assert_eq!(complaints, ["a\u{fffd}", "why"]);
    }

    #[test]
    fn nobody_waits_for_a_program_that_the_server_left_behind() {
        let (output, mut input) = io::pipe().unwrap();
        let complaint = last_complaint(output);
        input.write_all(b"why\n").unwrap();
        let (sender, answer) = channel();
        thread::spawn(move || sender.send(complaint()));
        assert_eq!(answer.recv_timeout(10 * LAST_WORDS), Ok(Some("why".into())));
        drop(input);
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
    fn a_replaced_text_is_sent_as_a_whole() {
        let change = Change::new(vec![Edit::new(4..4, "x")]).unwrap();
        let replace = Job::Replace(ID, Text::from("other"), 4);
        let (messages, _) = talk(vec![open("one"), ready(), replace, Job::Edit(ID, change)]);
        let whole = &messages[3]["params"];
        assert_eq!(whole["textDocument"]["version"], 4);
        assert_eq!(whole["contentChanges"], json!([{ "text": "other" }]));
        let next = &messages[4]["params"];
        assert_eq!(next["textDocument"]["version"], 5);
        let place = json!({ "line": 0, "character": 4 });
        let changes = json!([{ "range": { "start": place, "end": place }, "text": "x" }]);
        assert_eq!(next["contentChanges"], changes);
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
        assert_eq!(events, [Event::Faults { file: ID, index: 0, edits: 0, faults }]);
    }

    #[test]
    fn repeated_faults_of_a_check_move_with_the_text() {
        let place = |line| json!({ "line": line, "character": 0 });
        let fault = |source: &str, line: u64| {
            let range = json!({ "start": place(line), "end": place(line + 1) });
            json!({ "range": range, "severity": 2, "source": source, "message": source })
        };
        let say = |version: u64, faults: &[Value]| {
            let faults = json!({ "uri": OWN, "version": version, "diagnostics": faults });
            let method = "textDocument/publishDiagnostics";
            Job::Heard(Ok(json!({ "method": method, "params": faults })))
        };
        let (_, events) = talk(vec![
            open("a\nb\nc\n"),
            ready(),
            say(0, &[fault("check", 1), fault("own", 2)]),
            edit(0, "x\n"),
            say(1, &[fault("check", 1), fault("own", 3)]),
            edit(0, "y\n"),
            edit(0, "z\n"),
            say(3, &[fault("check", 1), fault("own", 5)]),
            Job::Save(ID),
            say(3, &[fault("check", 4), fault("own", 5)]),
            say(3, &[fault("check", 1), fault("check", 4)]),
        ]);
        let starts = events.iter().map(|event| match event {
            Event::Faults { faults, .. } => faults.iter().map(|fault| fault.start / 2).collect(),
            _ => Vec::new(),
        });
        let expected = [vec![1, 2], vec![2, 3], vec![4, 5], vec![4, 5], vec![1, 4]];
        assert_eq!(starts.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_server_receives_its_options() {
        let mut start = start("server");
        start.server.options.insert("untrustedWorkspace".into(), true);
        let (messages, _) = talk_as(&start, Vec::new());
        let options = &messages[0]["params"]["initializationOptions"];
        assert_eq!(*options, json!({ "untrustedWorkspace": true }));
    }

    #[test]
    fn the_diagnostics_of_a_server_without_this_feature_are_ignored() {
        let place = json!({ "line": 0, "character": 0 });
        let fault = json!({ "range": { "start": place, "end": place }, "message": "wrong" });
        let parameters = json!({ "uri": "file:///work/a%20b.rs", "diagnostics": [fault] });
        let message = json!({ "method": "textDocument/publishDiagnostics", "params": parameters });
        let mut start = start("server");
        let count = |start: &Start| {
            let (_, events) =
                talk_as(start, vec![open("a"), ready(), Job::Heard(Ok(message.clone()))]);
            events.iter().filter(|event| matches!(event, Event::Faults { .. })).count()
        };
        assert_eq!(count(&start), 1);
        start.server.features = vec![Feature::Hover, Feature::Format];
        assert_eq!(count(&start), 0);
    }

    #[test]
    fn faults_go_away_with_their_server() {
        let (sender, jobs) = channel();
        for job in [open("a"), ready(), edit(0, "b"), Job::Heard(Err("it has ended".into()))] {
            sender.send(job).unwrap();
        }
        let (events, told) = channel();
        let tell = move |event| events.send(event).unwrap();
        let start = start("server");
        let mut client = Client::new(Vec::new(), &start, channel().0, &tell);
        assert!(client.work(jobs).is_err());
        let expected = Event::Faults { file: ID, index: 0, edits: 1, faults: Vec::new() };
        assert_eq!(told.try_iter().last(), Some(expected));
    }

    #[test]
    fn a_text_that_comes_late_goes_on_counting() {
        let open = Job::Open(ID, "/work/a.rs".into(), Text::from("a"), 7);
        let change = Change::new(vec![Edit::new(0..0, "b")]).unwrap();
        let (messages, _) = talk(vec![ready(), open, Job::Edit(ID, change)]);
        let versions = messages[2..].iter().map(|message| &message["params"]["textDocument"]);
        let versions: Vec<_> = versions.map(|document| document["version"].as_u64()).collect();
        assert_eq!(versions, [Some(7), Some(8)]);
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

    /// Opens a text in a server that is ready, and returns the messages after that and the results
    /// of the questions. The first question has the number 1 for the server.
    fn consult(
        text: &str,
        jobs: impl FnOnce(&dyn Fn(Question) -> Job) -> Vec<Job>,
    ) -> (Vec<Value>, Vec<Result<Answer, Problem>>) {
        consult_after(ready(), text, jobs)
    }

    fn consult_after(
        ready: Job,
        text: &str,
        jobs: impl FnOnce(&dyn Fn(Question) -> Job) -> Vec<Job>,
    ) -> (Vec<Value>, Vec<Result<Answer, Problem>>) {
        let (sender, replies) = channel();
        let ask = |question| Job::Ask(ID, question, Later::new(7, sender.clone()));
        let mut all = vec![ready, open(text)];
        all.extend(jobs(&ask));
        let (messages, _) = talk(all);
        drop(sender);
        let results = replies.iter().map(|reply| match reply {
            FromHost::Reply(Reply { result, .. }) => result,
            FromHost::Event(event) => panic!("{event:?}"),
        });
        (messages[3..].to_vec(), results.collect())
    }

    #[expect(clippy::needless_pass_by_value, reason = "the callers make the value for it")]
    fn answer(id: u64, result: Value) -> Job {
        Job::Heard(Ok(json!({ "id": id, "result": result })))
    }

    fn failure(id: u64, code: i32) -> Job {
        Job::Heard(Ok(json!({ "id": id, "error": { "code": code, "message": "no" } })))
    }

    fn edit(position: usize, text: &str) -> Job {
        Job::Edit(ID, Change::new(vec![Edit::new(position..position, text)]).unwrap())
    }

    #[test]
    fn a_description_is_about_the_name_at_a_position() {
        let hover = json!({ "contents": { "value": "```\nmod x\nlet ab: u8\n```\nText" } });
        let (messages, results) =
            consult("🦀ab", |ask| vec![ask(Question::Describe(2)), answer(1, hover)]);
        assert_eq!(messages[0]["method"], "textDocument/hover");
        assert_eq!(messages[0]["params"]["position"], json!({ "line": 0, "character": 3 }));
        let text = vec![Passage { text: "Text".into(), ..Passage::default() }];
        let title = "let ab: u8".into();
        assert_eq!(results, [Ok(Answer::Description { title, text })]);
    }

    fn adds(text: &str) -> Value {
        let start = json!({ "line": 0, "character": 0 });
        json!({ "range": { "start": start, "end": start }, "newText": text })
    }

    fn import(list: u64) -> Question {
        Question::Import { list, entry: 0 }
    }

    fn methods(messages: &[Value]) -> Vec<&str> {
        messages.iter().filter_map(|message| message["method"].as_str()).collect()
    }

    #[test]
    fn an_edit_waits_until_the_server_has_told_the_import() {
        let item = json!({ "label": "ab", "data": 5 });
        let (messages, results) = consult("a", |ask| {
            let resolved = json!({ "label": "ab", "additionalTextEdits": [adds("use ab;\n")] });
            let list = answer(1, json!({ "items": [{ "label": "b" }, item] }));
            vec![
                ask(Question::Complete(1)),
                list,
                ask(import(1)),
                edit(1, "b"),
                answer(2, resolved),
            ]
        });
        let expected =
            ["textDocument/completion", "completionItem/resolve", "textDocument/didChange"];
        assert_eq!(methods(&messages), expected);
        assert_eq!(messages[1]["params"], item);
        let change = Change::new(vec![Edit::new(0..0, "use ab;\n")]).unwrap();
        assert_eq!(results[1..], [Ok(Answer::Change(change))]);
    }

    #[test]
    fn an_entry_is_found_again_after_more_letters() {
        let item = |data| json!([{ "label": "xy" }, { "label": "abc", "data": data }]);
        let (messages, results) = consult("🦀a", |ask| {
            vec![
                ask(Question::Complete(2)),
                answer(1, item(5)),
                edit(2, "b"),
                edit(0, "\n"),
                ask(import(1)),
                answer(2, item(6)),
                answer(3, json!({ "additionalTextEdits": [] })),
                edit(4, "c"),
                ask(import(1)),
                answer(4, Value::Null),
            ]
        });
        assert_eq!(messages[3]["params"]["position"], json!({ "line": 1, "character": 4 }));
        assert_eq!(messages[4]["params"]["data"], 6);
        assert_eq!(results[1..], [Ok(Answer::Change(Change::default())), Err(Problem::Outdated)]);
    }

    #[test]
    fn an_entry_of_an_old_or_unknown_list_is_outdated() {
        let (_, results) = consult("a", |ask| {
            let mut jobs = Vec::new();
            for id in 1..=3 {
                jobs.extend([ask(Question::Complete(1)), answer(id, json!([{ "label": "a" }]))]);
            }
            jobs.extend([ask(import(1)), ask(import(9))]);
            jobs.push(ask(Question::Import { list: 3, entry: 1 }));
            jobs
        });
        assert_eq!(results[3..], [const { Err(Problem::Outdated) }; 3]);
    }

    #[test]
    fn a_server_without_more_to_say_has_the_import_in_its_list() {
        let (sender, replies) = channel();
        let ask = |question| Job::Ask(ID, question, Later::new(7, sender.clone()));
        let list = json!([{ "label": "a", "additionalTextEdits": [adds("b")] }]);
        let ready = Job::Heard(Ok(json!({ "id": 0, "result": {} })));
        talk(vec![ready, open("a"), ask(Question::Complete(1)), answer(1, list), ask(import(1))]);
        let change = Change::new(vec![Edit::new(0..0, "b")]).unwrap();
        let result = Ok(Answer::Change(change));
        assert_eq!(replies.try_iter().last(), Some(FromHost::Reply(Reply { id: 7, result })));
    }

    #[test]
    fn a_definition_can_be_a_place_or_a_link_in_any_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = dunce::canonicalize(folder.path()).unwrap().join("ü 1.rs");
        std::fs::write(&path, "//\r\n🦀ab\r\n").unwrap();
        let range = |line, character| {
            let place = json!({ "line": line, "character": character });
            json!({ "start": place, "end": place })
        };
        let there = json!({ "uri": uri(&path), "range": range(1, 2) });
        let here = json!({ "targetUri": "file:///work/a%20b.rs", "targetRange": range(0, 0),
            "targetSelectionRange": range(0, 3) });
        let other = json!({ "uri": "https://a.b/c", "range": range(0, 0) });
        let (messages, results) = consult("🦀ab", |ask| {
            vec![
                ask(Question::Define(1)),
                answer(1, there.clone()),
                ask(Question::Define(1)),
                answer(2, json!([here, there, here, other])),
                ask(Question::Define(1)),
                answer(3, Value::Null),
            ]
        });
        assert_eq!(messages[0]["method"], "textDocument/definition");
        let there = Spot { path: path.to_str().unwrap().into(), position: 4 };
        let here = Spot { path: "/work/a b.rs".into(), position: 2 };
        let expected = [vec![there.clone()], vec![here, there], Vec::new()];
        assert_eq!(results, expected.map(|spots| Ok(Answer::Spots(spots))));
    }

    #[test]
    fn each_position_has_its_syntax_nodes() {
        let range = |start: u64, end: u64| {
            json!({ "start": { "line": 0, "character": start },
                "end": { "line": 0, "character": end } })
        };
        let outer = json!({ "range": range(0, 6), "parent": { "range": range(0, 6) } });
        let nodes = json!([{ "range": range(2, 4), "parent": outer }, { "range": range(0, 6) }]);
        let (messages, results) = consult("🦀ab()", |ask| {
            let ask = |positions: &[usize]| ask(Question::SyntaxNodes(positions.to_vec()));
            vec![ask(&[1, 0]), answer(1, nodes), ask(&[0]), answer(2, Value::Null)]
        });
        assert_eq!(messages[0]["method"], "textDocument/selectionRange");
        let place = |character| json!({ "line": 0, "character": character });
        assert_eq!(messages[0]["params"]["positions"], json!([place(2), place(0)]));
        let nodes = |nodes| Ok(Answer::SyntaxNodes(nodes));
        assert_eq!(results, [nodes(vec![vec![1..3, 0..5], vec![0..5]]), nodes(Vec::new())]);
    }

    fn symbol(name: &str, kind: &str, container: &str, spot: (&str, usize), line: usize) -> Symbol {
        let spot = Spot { path: spot.0.into(), position: spot.1 };
        Symbol { name: name.into(), kind: kind.into(), container: container.into(), spot, line }
    }

    #[test]
    fn the_symbols_of_a_file_are_a_tree_or_a_list() {
        let at = |line: u64, character: u64| {
            let place = json!({ "line": line, "character": character });
            json!({ "start": place, "end": place })
        };
        let field =
            json!({ "name": "b", "kind": 8, "range": at(1, 0), "selectionRange": at(1, 2) });
        let tree = json!([
            { "name": "f", "kind": 12, "range": at(2, 0), "selectionRange": at(2, 0) },
            { "name": "A", "kind": 23, "range": at(0, 0), "selectionRange": at(0, 2),
              "children": [field] },
        ]);
        let list = json!([
            { "name": "g", "kind": 99, "location": { "uri": OWN, "range": at(2, 0) },
              "containerName": "m" },
            { "name": "none", "kind": 1 },
        ]);
        let (messages, results) = consult("🦀A\n  b\nf", |ask| {
            let ask = || ask(Question::Symbols);
            vec![ask(), answer(1, tree), ask(), answer(2, list), ask(), answer(3, Value::Null)]
        });
        assert_eq!(messages[0]["method"], "textDocument/documentSymbol");
        let own = |position| ("/work/a b.rs", position);
        let tree = vec![
            symbol("A", "struct", "", own(1), 0),
            symbol("b", "field", "A", own(5), 1),
            symbol("f", "function", "", own(7), 2),
        ];
        let list = vec![symbol("g", "", "m", own(7), 2)];
        let answers = [tree, list, Vec::new()]
            .map(|symbols| Ok(Answer::Symbols { root: "/work".into(), symbols }));
        assert_eq!(results, answers);
    }

    #[test]
    fn a_search_has_the_best_match_first() {
        let folder = tempfile::tempdir().unwrap();
        let path = dunce::canonicalize(folder.path()).unwrap().join("b.rs");
        std::fs::write(&path, "//\r\n🦀 ab\r\n").unwrap();
        let item = |name: &str, uri: &str, line: u64, character: u64| {
            let place = json!({ "line": line, "character": character });
            let location = json!({ "uri": uri, "range": { "start": place, "end": place } });
            json!({ "name": name, "kind": 12, "containerName": "m", "location": location })
        };
        let there = uri(&path);
        let found = json!([
            item("a_b", OWN, 0, 0),
            item("cab", OWN, 0, 1),
            item("abc", OWN, 0, 1),
            item("gone", "file:///work/gone.rs", 0, 0),
            item("Ab", there.as_str(), 1, 3),
        ]);
        let (messages, results) = consult("ab", |ask| {
            let ask = |query: &str| ask(Question::ProjectSymbols(query.into()));
            vec![ask("a"), ask("ab"), answer(2, found), failure(1, -32801)]
        });
        assert_eq!(methods(&messages), ["workspace/symbol", "$/cancelRequest", "workspace/symbol"]);
        assert_eq!(messages[2]["params"]["query"], "ab");
        let found = |name: &str, path: &str, position, line| {
            symbol(name, "function", "m", (path, position), line)
        };
        let symbols = vec![
            found("Ab", path.to_str().unwrap(), 5, 1),
            found("abc", "/work/a b.rs", 1, 0),
            found("cab", "/work/a b.rs", 1, 0),
            found("a_b", "/work/a b.rs", 0, 0),
        ];
        let answer = Answer::Symbols { root: "/work".into(), symbols };
        assert_eq!(results, [Err(Problem::Outdated), Ok(answer)]);
    }

    #[test]
    fn references_have_the_content_of_their_lines() {
        let folder = tempfile::tempdir().unwrap();
        let path = dunce::canonicalize(folder.path()).unwrap().join("b.rs");
        std::fs::write(&path, "//\r\n  🦀 ab(ab)\r\n").unwrap();
        let place = |uri: &str, line, character| {
            let place = json!({ "line": line, "character": character });
            json!({ "uri": uri, "range": { "start": place, "end": place } })
        };
        let there = uri(&path);
        let there = there.as_str();
        let found = json!([place(OWN, 0, 0), place(there, 1, 5), place(there, 1, 8)]);
        let (messages, results) = consult("ab", |ask| {
            let ask = || ask(Question::References(1));
            vec![ask(), answer(1, found), ask(), answer(2, Value::Null)]
        });
        assert_eq!(messages[0]["method"], "textDocument/references");
        assert_eq!(messages[0]["params"]["context"], json!({ "includeDeclaration": true }));
        let found = |path: &str, position, line, text: &str| Reference {
            spot: Spot { path: path.into(), position },
            line,
            text: text.into(),
        };
        let there = path.to_str().unwrap();
        let expected = vec![
            found("/work/a b.rs", 0, 0, "ab"),
            found(there, 7, 1, "🦀 ab(ab)"),
            found(there, 10, 1, "🦀 ab(ab)"),
        ];
        let expected = [expected, Vec::new()].map(|found| Ok(Answer::References(found)));
        assert_eq!(results, expected);
    }

    #[test]
    fn a_rename_can_have_two_shapes() {
        let folder = tempfile::tempdir().unwrap();
        let path = dunce::canonicalize(folder.path()).unwrap().join("b.rs");
        std::fs::write(&path, "\nab").unwrap();
        let edits = |line, character| {
            let start = json!({ "line": line, "character": character });
            let end = json!({ "line": line, "character": character + 2 });
            json!([{ "range": { "start": start, "end": end }, "newText": "x" }])
        };
        let (here, there) = ("file:///work/a%20b.rs", uri(&path));
        let list = json!([
            { "textDocument": { "uri": there, "version": null }, "edits": edits(1, 0) },
            { "textDocument": { "uri": here, "version": 0 }, "edits": edits(0, 5) },
            { "textDocument": { "uri": here, "version": 0 }, "edits": edits(0, 2) },
        ]);
        let mut map = json!({});
        map[here] = json!([edits(0, 2)[0], edits(0, 5)[0]]);
        map[there] = edits(1, 0);
        let rename = || Question::Rename(1, "x".into());
        let (messages, results) = consult("🦀ab ab", |ask| {
            vec![
                ask(rename()),
                answer(1, json!({ "documentChanges": list })),
                ask(rename()),
                answer(2, json!({ "changes": map })),
                ask(rename()),
                answer(3, Value::Null),
            ]
        });
        assert_eq!(messages[0]["method"], "textDocument/rename");
        assert_eq!(messages[0]["params"]["newName"], "x");
        let change = |path: &str, ranges: &[usize]| {
            let edits = ranges.iter().map(|&start| Edit::new(start..start + 2, "x"));
            FileChange { path: path.into(), change: Change::new(edits.collect()).unwrap() }
        };
        let mut changes =
            vec![change("/work/a b.rs", &[1, 4]), change(path.to_str().unwrap(), &[1])];
        changes.sort_by(|one, other| one.path.cmp(&other.path));
        let changes = Ok(Answer::Changes(changes));
        assert_eq!(results, [changes.clone(), changes, Ok(Answer::Changes(Vec::new()))]);
    }

    #[test]
    fn a_file_with_another_server_can_differ_from_the_disk() {
        let folder = tempfile::tempdir().unwrap();
        let path = dunce::canonicalize(folder.path()).unwrap().join("b.rs");
        std::fs::write(&path, "ab\nab\n").unwrap();
        let range = json!({ "start": { "line": 1, "character": 0 },
            "end": { "line": 1, "character": 2 } });
        let place = json!({ "uri": uri(&path), "range": range });
        let mut map = json!({ "changes": {} });
        map["changes"][uri(&path)] = json!([{ "range": range, "newText": "x" }]);
        let other = FileId(4);
        let rename = || Question::Rename(0, "x".into());
        let (_, results) = consult("ab", |ask| {
            let edit =
                |range, text| Job::Edit(other, Change::new(vec![Edit::new(range, text)]).unwrap());
            vec![
                Job::OpenElsewhere(other, path.clone(), Text::from("//\nab\nab\n")),
                ask(Question::Define(0)),
                answer(1, place.clone()),
                ask(rename()),
                answer(2, map.clone()),
                ask(Question::Define(0)),
                edit(0..3, ""),
                ask(rename()),
                answer(4, map.clone()),
                edit(1..5, ""),
                ask(Question::Define(0)),
                answer(5, place),
                Job::Close(other),
                ask(rename()),
                answer(6, map),
            ]
        });
        let path = path.to_str().unwrap().to_owned();
        let spot = Spot { path: path.clone(), position: 6 };
        assert_eq!(results[0], Ok(Answer::Spots(vec![spot])));
        assert_eq!(results[1], Err(not_saved(&path)));
        assert_eq!(results[2], Err(Problem::Outdated));
        let change = Change::new(vec![Edit::new(3..5, "x")]).unwrap();
        let renamed = Ok(Answer::Changes(vec![FileChange { path: path.clone(), change }]));
        assert_eq!(results[3], renamed);
        assert_eq!(results[4], Err(not_saved(&path)));
        assert_eq!(results[5], renamed);
    }

    #[test]
    fn a_rename_that_moves_a_file_is_refused_as_a_whole() {
        let range =
            json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } });
        let edit = json!({ "textDocument": { "uri": "file:///work/a%20b.rs" },
            "edits": [{ "range": range, "newText": "b" }] });
        let file = json!({ "kind": "rename", "oldUri": "file:///work/a.rs", "newUri": "file:///work/b.rs" });
        let (_, results) = consult("a", |ask| {
            let result = json!({ "documentChanges": [edit, file] });
            vec![ask(Question::Rename(0, "b".into())), answer(1, result)]
        });
        assert!(matches!(&results[..], [Err(Problem::System(_))]), "{results:?}");
    }

    #[test]
    fn an_edit_of_another_file_makes_a_rename_void() {
        let other = FileId(4);
        let (_, results) = consult("a", |ask| {
            vec![
                Job::Open(other, "/work/b.rs".into(), Text::from("a"), 0),
                ask(Question::Rename(0, "b".into())),
                ask(Question::Format),
                Job::Edit(other, Change::default()),
                answer(1, json!({})),
                answer(2, Value::Null),
            ]
        });
        assert_eq!(results, [Err(Problem::Outdated), Ok(Answer::Change(Change::default()))]);
    }

    #[test]
    fn a_question_before_the_server_is_ready_has_no_server() {
        let (sender, replies) = channel();
        let question = Job::Ask(ID, Question::Describe(0), Later::new(7, sender));
        let (messages, _) = talk(vec![open("a"), question, ready()]);
        assert_eq!(messages.len(), 3);
        let result = Err(Problem::NoServer);
        assert_eq!(replies.iter().collect::<Vec<_>>(), [FromHost::Reply(Reply { id: 7, result })]);
    }

    #[test]
    fn an_edit_makes_the_questions_before_it_void() {
        let (messages, results) = consult("a", |ask| {
            vec![ask(Question::Describe(0)), edit(0, "b"), answer(1, Value::Null)]
        });
        assert_eq!(results, [Err(Problem::Outdated)]);
        assert_eq!(messages[2]["method"], "$/cancelRequest");
        assert_eq!(messages[2]["params"]["id"], 1);
    }

    #[test]
    fn each_question_has_an_answer_when_the_file_or_the_server_goes_away() {
        let describe = || Question::Describe(0);
        let (_, results) = consult("a", |ask| {
            vec![ask(describe()), Job::Close(ID), ask(describe()), Job::Stop, ask(describe())]
        });
        let expected = [Problem::Outdated, Problem::NoServer, Problem::NoServer];
        assert_eq!(results, expected.map(Err));
        let (_, results) = consult("a", |ask| vec![ask(describe())]);
        assert_eq!(results, [Err(Problem::NoServer)]);
    }

    #[test]
    fn a_signature_marks_its_current_parameter() {
        let sign = |result: Value| {
            let ask = |ask: &dyn Fn(Question) -> Job| {
                vec![ask(Question::Signature(1)), answer(1, result)]
            };
            let (messages, mut results) = consult("f(", ask);
            assert_eq!(messages[0]["method"], "textDocument/signatureHelp");
            let Ok(Answer::Signature(signature)) = results.remove(0) else { panic!("{results:?}") };
            signature
        };
        let parameters = |names: &[&str]| -> Value {
            names.iter().map(|name| json!({ "label": name })).collect()
        };
        // The name of the parameter is also in the name of the function.
        let label = "fn é_a(a, a: (u8,\n u8)) -> a";
        let signature =
            json!({ "label": label, "parameters": parameters(&["a", "a: (u8,\n u8)"]) });
        let one = json!({ "signatures": [{ "label": "g()" }, signature], "activeSignature": 1 });
        let marked = |label: &str, parameter| Some(Signature { label: label.into(), parameter });
        let label = "fn é_a(a, a: (u8,  u8)) -> a";
        assert_eq!(sign(one.clone()), marked(label, 7..8));
        let mut two = one.clone();
        two["activeParameter"] = json!(1);
        assert_eq!(sign(two), marked(label, 10..22));
        let mut three = one;
        three["signatures"][1]["activeParameter"] = json!(2);
        assert_eq!(sign(three), marked(label, 0..0));
        assert_eq!(sign(json!({ "signatures": [{ "label": "g()" }] })), marked("g()", 0..0));
        assert_eq!(sign(json!({ "signatures": [] })), None);
        assert_eq!(sign(Value::Null), None);
    }

    /// The greeting of a server that adds the edits of a code action later.
    fn resolving() -> Job {
        let capabilities = json!({ "codeActionProvider": { "resolveProvider": true } });
        Job::Heard(Ok(json!({ "id": 0, "result": { "capabilities": capabilities } })))
    }

    /// The edits of a code action that adds a text at the start of the file.
    fn adding(text: &str) -> Value {
        json!({ "documentChanges": [{ "textDocument": { "uri": OWN }, "edits": [adds(text)] }] })
    }

    fn added(text: &str) -> Answer {
        let change = Change::new(vec![Edit::new(0..0, text)]).unwrap();
        Answer::Changes(vec![FileChange { path: "/work/a b.rs".into(), change }])
    }

    #[test]
    fn the_fixes_of_an_error_come_first_and_get_their_edits_later() {
        let report = |start: u64, end: u64| {
            json!({ "range": { "start": { "line": 0, "character": start },
                "end": { "line": 0, "character": end } }, "message": "no" })
        };
        let reports =
            json!({ "uri": OWN, "diagnostics": [report(0, 1), report(3, 4), report(5, 6)] });
        let reports = json!({ "method": "textDocument/publishDiagnostics", "params": reports });
        let fix = json!({ "title": "Import it\nnow", "kind": "quickfix", "data": 5 });
        let actions = json!([
            { "title": "Extract", "kind": "refactor.extract.function", "data": 1 },
            { "title": "Only a command", "command": { "command": "x" } },
            { "title": "An old command", "command": "x" },
            { "title": "Off", "kind": "quickfix", "data": 1, "disabled": { "reason": "no" } },
            fix,
            { "title": "Best", "kind": "quickfix", "isPreferred": true, "edit": adding("b") },
        ]);
        let act = |entry| Question::Act(ActionId { server: 0, list: 1, entry });
        let (messages, results) = consult_after(resolving(), "🦀ab cd", |ask| {
            vec![
                Job::Heard(Ok(reports)),
                ask(Question::Actions(2..3)),
                answer(1, actions),
                ask(act(1)),
                answer(2, json!({ "title": "Import it", "edit": adding("use a;\n") })),
                ask(act(0)),
                ask(act(9)),
                ask(act(2)),
                answer(3, json!({ "title": "Extract", "command": { "command": "x" } })),
            ]
        });
        let expected = ["textDocument/codeAction", "codeAction/resolve", "codeAction/resolve"];
        assert_eq!(methods(&messages), expected);
        let parameters = &messages[0]["params"];
        assert_eq!(parameters["context"]["diagnostics"], json!([report(3, 4)]));
        assert_eq!(parameters["range"]["start"], json!({ "line": 0, "character": 3 }));
        assert_eq!(messages[1]["params"], fix);
        let action = |entry, title: &str, kind| {
            let id = ActionId { server: 0, list: 1, entry };
            Action { id, title: title.into(), kind }
        };
        let actions = vec![
            action(0, "Best", ActionKind::Fix),
            action(1, "Import it", ActionKind::Fix),
            action(2, "Extract", ActionKind::Extract),
        ];
        assert_eq!(results[0], Ok(Answer::Actions(actions)));
        assert_eq!(results[1..3], [Ok(added("use a;\n")), Ok(added("b"))]);
        assert_eq!(results[3], Err(Problem::Outdated));
        assert!(matches!(&results[4], Err(Problem::System(_))), "{results:?}");
    }

    #[test]
    fn an_edit_makes_the_list_of_actions_void() {
        let id = ActionId { server: 0, list: 1, entry: 0 };
        let act = || Question::Act(id);
        let (messages, results) = consult("a", |ask| {
            vec![
                ask(Question::Actions(0..0)),
                answer(1, json!([{ "title": "A", "edit": adding("b") }, { "title": "B" }])),
                ask(act()),
                edit(0, "b"),
                ask(act()),
            ]
        });
        assert_eq!(methods(&messages), ["textDocument/codeAction", "textDocument/didChange"]);
        let action = Action { id, title: "A".into(), kind: ActionKind::Refactor };
        assert_eq!(results[0], Ok(Answer::Actions(vec![action])));
        assert_eq!(results[1..], [Ok(added("b")), Err(Problem::Outdated)]);
    }

    /// The greeting of a server that corrects imports.
    fn organizing() -> Job {
        let kinds = ["quickfix", "source.organizeImports"];
        let capabilities = json!({ "codeActionProvider": { "codeActionKinds": kinds } });
        Job::Heard(Ok(json!({ "id": 0, "result": { "capabilities": capabilities } })))
    }

    /// The action that a server names for the imports, with the edits of one file.
    fn organizes(uri: &str, edits: &Value) -> Value {
        let change = json!({ "textDocument": { "uri": uri, "version": 0 }, "edits": edits });
        json!([{ "title": "Organize Imports", "kind": "source.organizeImports",
            "edit": { "documentChanges": [change] } }])
    }

    const OWN: &str = "file:///work/a%20b.rs";

    #[test]
    fn wrong_imports_come_before_the_usual_form() {
        let (messages, results) = consult_after(organizing(), "🦀\nab", |ask| {
            let result = organizes(OWN, &json!([adds("import a\n")]));
            vec![ask(Question::Organize), answer(1, result)]
        });
        assert_eq!(methods(&messages), ["textDocument/codeAction"]);
        let parameters = &messages[0]["params"];
        assert_eq!(parameters["context"]["only"], json!(["source.organizeImports"]));
        assert_eq!(parameters["range"]["start"], json!({ "line": 0, "character": 0 }));
        assert_eq!(parameters["range"]["end"], json!({ "line": 1, "character": 2 }));
        let change = Change::new(vec![Edit::new(0..0, "import a\n")]).unwrap();
        assert_eq!(results, [Ok(Answer::Imports(change))]);
    }

    #[test]
    fn a_file_without_wrong_imports_gets_its_usual_form_at_once() {
        let edits = json!([adds("b")]);
        let nothing = [
            answer(1, Value::Null),
            answer(1, json!([])),
            answer(1, json!([{ "title": "a", "kind": "source.organizeImports" }])),
            answer(
                1,
                json!([{ "title": "a", "kind": "quickfix",
                "edit": organizes(OWN, &edits)[0]["edit"] }]),
            ),
            answer(1, organizes(OWN, &json!([]))),
            answer(1, organizes("file:///work/other.rs", &edits)),
            answer(1, organizes(OWN, &json!([{}]))),
            failure(1, -32603),
        ];
        for heard in nothing {
            let shown = format!("{heard:?}");
            let (messages, results) = consult_after(organizing(), "a", |ask| {
                vec![ask(Question::Organize), heard, answer(2, edits.clone())]
            });
            let expected = ["textDocument/codeAction", "textDocument/formatting"];
            assert_eq!(methods(&messages), expected, "{shown}");
            let change = Change::new(vec![Edit::new(0..0, "b")]).unwrap();
            assert_eq!(results, [Ok(Answer::Change(change))], "{shown}");
        }
    }

    #[test]
    fn a_server_without_imports_is_asked_for_the_usual_form_only() {
        let (messages, results) =
            consult("a", |ask| vec![ask(Question::Organize), answer(1, Value::Null)]);
        assert_eq!(methods(&messages), ["textDocument/formatting"]);
        assert_eq!(results, [Ok(Answer::Change(Change::default()))]);
    }

    #[test]
    fn imports_that_take_too_long_do_not_hold_up_the_usual_form() {
        let (sender, replies) = channel();
        let mut later = Later::new(7, sender);
        later.asked -= Duration::from_secs(1);
        let jobs = vec![
            organizing(),
            open("a"),
            Job::Ask(ID, Question::Organize, later),
            Job::Save(ID),
            answer(1, organizes(OWN, &json!([adds("late")]))),
            answer(2, json!([adds("b")])),
        ];
        let (messages, _) = talk(jobs);
        let expected = ["textDocument/codeAction", "$/cancelRequest", "textDocument/formatting"];
        assert_eq!(methods(&messages[3..])[..3], expected);
        let result = Ok(Answer::Change(Change::new(vec![Edit::new(0..0, "b")]).unwrap()));
        assert_eq!(replies.iter().collect::<Vec<_>>(), [FromHost::Reply(Reply { id: 7, result })]);
    }

    #[test]
    fn a_server_that_thinks_too_long_is_not_waited_for() {
        let (sender, replies) = channel();
        let mut later = Later::new(7, sender);
        later.asked -= Duration::from_secs(2);
        talk(vec![ready(), open("a"), Job::Ask(ID, Question::Format, later), Job::Save(ID)]);
        let result = Err(Problem::Outdated);
        assert_eq!(replies.iter().collect::<Vec<_>>(), [FromHost::Reply(Reply { id: 7, result })]);
    }

    #[cfg(unix)]
    #[test]
    fn a_server_that_takes_nothing_holds_up_no_save() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("server");
        let greeting = r#"Content-Length: 20\r\n\r\n{"id":0,"result":{}}"#;
        let script = format!("#!/bin/sh\nprintf '{greeting}'\nexec sleep 60\n");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (sender, replies) = channel();
        let program = program.to_str().unwrap().to_owned();
        let tell: Tell = Arc::new(|_| {});
        let server = Server::start(Start { root: folder.path().into(), ..start(&program) }, tell);
        server.send(Job::Open(
            ID,
            "/work/a.rs".into(),
            Text::from("a\n".repeat(1 << 20).as_str()),
            0,
        ));
        let is_ready = |result: &Result<_, _>| *result != Err(Problem::NoServer);
        let result = std::iter::from_fn(|| {
            server.send(Job::Ask(ID, Question::Format, Later::new(7, sender.clone())));
            let reply = replies.recv_timeout(Duration::from_secs(20)).unwrap();
            let FromHost::Reply(Reply { result, .. }) = reply else { panic!("an event") };
            thread::sleep(Duration::from_millis(10));
            Some(result)
        });
        assert_eq!(result.take(1000).find(is_ready), Some(Err(Problem::Outdated)));
    }

    #[test]
    fn a_server_can_refuse_a_question() {
        let refuse = |code| {
            let (_, results) =
                consult("a", |ask| vec![ask(Question::Describe(0)), failure(1, code)]);
            results
        };
        assert_eq!(refuse(-32800), [Err(Problem::Outdated)]);
        assert_eq!(refuse(-32603), [Err(Problem::System("no".into()))]);
    }

    #[test]
    fn an_older_request_does_not_replace_the_list_of_actions() {
        let edit = json!({ "changes": { "file:///work/a%20b.rs": [adds("b")] } });
        let list = |title| json!([{ "title": title, "kind": "quickfix", "edit": edit }]);
        let (messages, results) = consult("a", |ask| {
            let act = Question::Act(ActionId { server: 0, list: 2, entry: 0 });
            vec![
                ask(Question::Actions(0..0)),
                ask(Question::Actions(0..1)),
                failure(1, -32801),
                answer(2, list("new")),
                answer(3, list("old")),
                ask(act),
            ]
        });
        assert!(matches!(results.last(), Some(Ok(Answer::Changes(_)))), "{results:?}");
        let expected = ["textDocument/codeAction", "$/cancelRequest", "textDocument/codeAction"];
        assert_eq!(methods(&messages), expected);
    }

    #[test]
    fn a_question_is_asked_again_when_the_server_learned_something_new() {
        let (messages, results) = consult("a", |ask| {
            let hover = json!({ "contents": { "kind": "plaintext", "value": "act" } });
            vec![
                ask(Question::Describe(0)),
                failure(1, DROPPED[0]),
                failure(2, DROPPED[1]),
                answer(3, hover),
            ]
        });
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[2]["id"], 3);
        assert_eq!(messages[2]["params"], messages[0]["params"]);
        assert!(matches!(&results[..], [Ok(Answer::Description { .. })]), "{results:?}");
    }

    fn status(quiescent: bool) -> Job {
        let parameters = json!({ "health": "ok", "quiescent": quiescent });
        Job::Heard(Ok(json!({ "method": "experimental/serverStatus", "params": parameters })))
    }

    #[test]
    fn each_new_state_of_the_server_is_told() {
        let repeated = [status(false), status(false), status(true), status(true), status(false)];
        let jobs = [open("a"), ready()].into_iter().chain(repeated);
        let (_, events) = talk_with_states(jobs.collect());
        let states =
            [ServerState::Ready, ServerState::Loading, ServerState::Ready, ServerState::Loading];
        assert_eq!(events, states.map(|state| Event::ServerState { server: SERVER, state }));
        assert_eq!(talk_with_states(vec![open("a")]).1, []);
    }

    #[test]
    fn a_problem_of_the_server_is_told_once() {
        let status = |health: &str, message: Value| {
            let parameters = json!({ "health": health, "quiescent": true, "message": message });
            Job::Heard(Ok(json!({ "method": "experimental/serverStatus", "params": parameters })))
        };
        let broken = || status("warning", "no\n\n  library".into());
        let jobs =
            vec![ready(), status("ok", Value::Null), broken(), broken(), status("ok", Value::Null)];
        let (_, events) = talk(jobs);
        let notice = "The language server reported a problem: no library";
        assert_eq!(events, [Event::Notice(notice.into())]);
    }

    #[test]
    fn a_rename_waits_until_the_server_knows_the_whole_project() {
        let start = json!({ "line": 0, "character": 0 });
        let edit = json!({ "range": { "start": start, "end": start }, "newText": "b" });
        let part = json!({ "changes": { "file:///work/a%20b.rs": [edit] } });
        let rename = || Question::Rename(0, "b".into());
        let (messages, results) = consult("a", |ask| {
            vec![
                ask(rename()),
                status(false),
                ask(rename()),
                status(true),
                answer(1, part.clone()),
                ask(rename()),
                answer(2, part),
            ]
        });
        assert_eq!(results[..2], [const { Err(Problem::NoServer) }; 2]);
        assert!(matches!(&results[2..], [Ok(Answer::Changes(changes))] if changes.len() == 1));
        let expected = ["textDocument/rename", "$/cancelRequest", "textDocument/rename"];
        assert_eq!(methods(&messages), expected);
    }

    #[test]
    fn a_server_that_reads_the_project_is_not_ready() {
        let describe = || Question::Describe(0);
        let (_, results) = consult("a", |ask| {
            vec![
                status(false),
                ask(describe()),
                answer(1, Value::Null),
                ask(describe()),
                failure(2, -32801),
                status(true),
                ask(describe()),
                answer(3, Value::Null),
            ]
        });
        let nothing = Answer::Description { title: String::new(), text: Vec::new() };
        assert_eq!(results, [Err(Problem::NoServer), Err(Problem::NoServer), Ok(nothing)]);
    }

    #[test]
    fn a_server_that_is_missing_is_reported() {
        let (events, told) = channel();
        let missing = start("text-editor-server-that-is-not-there");
        let tell: Tell = Arc::new(move |event| events.send(event).unwrap());
        let _server = Server::start(Start { root: env::temp_dir(), ..missing }, tell);
        let Event::Notice(notice) = told.recv().unwrap() else { panic!("no notice") };
        assert!(notice.contains("is not running"), "{notice}");
        let ended = Event::ServerState { server: SERVER, state: ServerState::Ended };
        assert_eq!(told.recv(), Ok(ended));
    }
}
