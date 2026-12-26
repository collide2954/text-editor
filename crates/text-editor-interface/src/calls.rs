//! The calls of a plugin to the editor.

mod connection;
mod programs;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::rc::Rc;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

use crate::{
    Call, ConnectionId, FileId, FromPlugin, Opened, OpenedFolder, Outcome, Problem, RequestId,
    ServiceEvent, ToPlugin,
};
pub use connection::Connection;
use connection::{Event, FIRST};
use programs::Part;
pub use programs::{LARGEST_OUTPUT, ProgramOutput, RunningProgram};

pub const WRONG: &str = "The editor sent a wrong response";

/// The calls that wait for their outcome. The error of a call is a reason for the user.
#[derive(Debug)]
pub struct Calls {
    messages: UnboundedSender<FromPlugin>,
    next: Cell<u64>,
    waiting: RefCell<HashMap<RequestId, oneshot::Sender<Result<Outcome, Problem>>>>,
    /// The receivers of the samples. The first one belongs to the recording that is running.
    recordings: RefCell<VecDeque<(RequestId, UnboundedSender<Vec<i16>>)>>,
    /// The receivers of the output of each program.
    programs: RefCell<HashMap<RequestId, UnboundedSender<Part>>>,
    next_connection: Cell<u32>,
    connections: RefCell<HashMap<ConnectionId, UnboundedSender<Event>>>,
}

impl Calls {
    /// Creates the calls with the queue of the messages to the editor.
    pub fn new(messages: UnboundedSender<FromPlugin>) -> Self {
        Self {
            messages,
            next: Cell::new(1),
            waiting: RefCell::default(),
            recordings: RefCell::default(),
            programs: RefCell::default(),
            next_connection: Cell::new(FIRST),
            connections: RefCell::default(),
        }
    }

    /// Sends a call at once, and ignores its outcome.
    pub fn send(&self, call: Call) -> RequestId {
        let request = RequestId(self.next.get());
        self.next.set(request.0 + 1);
        let _ = self.messages.send(FromPlugin::Call { request, call });
        request
    }

    /// Sends a call at once. The future waits for its outcome.
    pub fn call(&self, call: Call) -> impl Future<Output = Result<Outcome, String>> + use<> {
        let (sender, outcome) = oneshot::channel();
        self.waiting.borrow_mut().insert(self.send(call), sender);
        async {
            let outcome = outcome.await.map_err(|_| "The plugin has stopped")?;
            outcome.map_err(|problem| problem.to_string())
        }
    }

    /// Starts a recording. The future waits for its end, and all samples arrive before that.
    pub fn record(
        &self,
    ) -> (impl Future<Output = Result<Outcome, String>> + use<>, UnboundedReceiver<Vec<i16>>) {
        let (sender, samples) = unbounded_channel();
        let request = RequestId(self.next.get());
        let end = self.call(Call::Record);
        self.recordings.borrow_mut().push_back((request, sender));
        (end, samples)
    }

    /// Handles a message about a call, and returns every other message.
    pub fn receive(&self, message: ToPlugin) -> Option<ToPlugin> {
        match message {
            ToPlugin::Replied { request, result } => {
                self.recordings.borrow_mut().retain(|(recording, _)| *recording != request);
                self.programs.borrow_mut().remove(&request);
                let waiting = self.waiting.borrow_mut().remove(&request);
                let unused = waiting.map(|sender| sender.send(result));
                // The caller did not wait for its new file or folder.
                match unused {
                    Some(Err(Ok(Outcome::Created { file }))) => {
                        self.send(Call::Finish { file, is_complete: false });
                    }
                    Some(Err(Ok(Outcome::Folder(OpenedFolder { folder, .. })))) => {
                        self.send(Call::CloseFolder { folder });
                    }
                    _ => {}
                }
                None
            }
            ToPlugin::Service(ServiceEvent::Recorded(samples)) => {
                if let Some((_, sender)) = self.recordings.borrow().front() {
                    let _ = sender.send(samples);
                }
                None
            }
            ToPlugin::Service(ServiceEvent::Printed { request, stream, text }) => {
                if let Some(sender) = self.programs.borrow().get(&request) {
                    let _ = sender.send((stream, text));
                }
                None
            }
            ToPlugin::Service(ServiceEvent::Received { connection, data })
                if connection.0 >= FIRST =>
            {
                self.tell(connection, Ok(data));
                None
            }
            ToPlugin::Service(ServiceEvent::Disconnected { connection, reason })
                if connection.0 >= FIRST =>
            {
                self.tell(connection, Err(reason));
                None
            }
            message => Some(message),
        }
    }

    /// Forwards an event, unless the plugin has closed the connection.
    fn tell(&self, connection: ConnectionId, event: Event) {
        if let Some(sender) = self.connections.borrow().get(&connection) {
            let _ = sender.send(event);
        }
    }
}

/// A new file in the downloads folder. It is deleted if it is dropped before it is complete.
#[derive(Debug)]
pub struct NewFile<'a> {
    calls: &'a Calls,
    file: Option<FileId>,
}

impl<'a> NewFile<'a> {
    pub async fn create(calls: &'a Calls, name: String) -> Result<Self, String> {
        match calls.call(Call::Create { name }).await? {
            Outcome::Created { file } => Ok(Self { calls, file: Some(file) }),
            _ => Err(WRONG.into()),
        }
    }

    pub async fn append(&self, content: Vec<u8>) -> Result<(), String> {
        let file = self.file.ok_or(WRONG)?;
        self.calls.call(Call::Append { file, content }).await.map(drop)
    }

    /// Completes the file under its name, and returns its path for a message.
    pub async fn finish(mut self) -> Result<String, String> {
        let file = self.file.take().ok_or(WRONG)?;
        match self.calls.call(Call::Finish { file, is_complete: true }).await? {
            Outcome::Finished { path } => Ok(path),
            _ => Err(WRONG.into()),
        }
    }
}

impl Drop for NewFile<'_> {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            self.calls.send(Call::Finish { file, is_complete: false });
        }
    }
}

/// A file that the user has selected. The editor closes it when this is dropped.
pub struct SelectedFile {
    calls: Rc<Calls>,
    opened: Opened,
}

impl SelectedFile {
    pub const fn new(calls: Rc<Calls>, opened: Opened) -> Self {
        Self { calls, opened }
    }

    pub const fn id(&self) -> FileId {
        self.opened.file
    }

    pub fn name(&self) -> &str {
        &self.opened.name
    }

    /// Returns the size in bytes.
    pub const fn size(&self) -> u64 {
        self.opened.size
    }
}

impl Drop for SelectedFile {
    fn drop(&mut self) {
        self.calls.send(Call::Finish { file: self.opened.file, is_complete: false });
    }
}

impl fmt::Debug for SelectedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.opened.fmt(f)
    }
}

impl PartialEq for SelectedFile {
    fn eq(&self, other: &Self) -> bool {
        self.opened == other.opened
    }
}

impl Eq for SelectedFile {}
