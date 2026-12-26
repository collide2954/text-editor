//! The services that a plugin uses through the editor. The user allows them once, and the editor
//! refuses a call that the manifest of the plugin does not name.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The number of samples in a second. All sound has one channel.
pub const RATE: u32 = 48_000;

/// The ID of a call, which the plugin chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RequestId(pub u64);

/// A file that the user has selected, or a new file in the downloads folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FileId(pub u32);

/// The maximum number of connections of a plugin at the same time.
pub const MOST_CONNECTIONS: usize = 51;

/// The maximum number of bytes that wait for a server on one connection.
pub const MOST_WAITING: usize = 1024 * 1024;

/// The maximum size in bytes of a file in the folder of a plugin, and of one in a project.
pub const LARGEST_FILE: usize = 4 * 1024 * 1024;

/// The ID of a connection, which the plugin chooses. Another connection can use it after the end of
/// the first one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ConnectionId(pub u32);

/// A call to the editor. Each one gets one [`Outcome`] or one [`Problem`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Call {
    /// Reads a secret of this plugin from the keyring of the system.
    LoadSecret {
        name: String,
    },
    SaveSecret {
        name: String,
        value: Vec<u8>,
    },
    /// Succeeds if there is no such secret.
    DeleteSecret {
        name: String,
    },
    /// Reads a part of a file that the user has selected.
    Read {
        file: FileId,
        start: u64,
        length: u32,
    },
    /// Creates a file in the downloads folder. It has another name until it is complete.
    Create {
        name: String,
    },
    /// Adds content to the end of a new file.
    Append {
        file: FileId,
        content: Vec<u8>,
    },
    /// Closes a file. If a new file is not complete, it is deleted. No other file is overwritten, so
    /// the name can get a number.
    Finish {
        file: FileId,
        is_complete: bool,
    },
    /// Adds samples to the playback, which starts with the first ones. The outcome arrives when they
    /// have been played. The playback ends after the samples with `is_end`.
    Play {
        samples: Vec<i16>,
        is_end: bool,
    },
    StopPlayback,
    /// Records until [`Call::StopRecording`]. The samples arrive as [`ServiceEvent::Recorded`].
    Record,
    StopRecording,
    /// Opens a connection to a server. The outcome arrives when the connection can transfer data, and
    /// the events of the connection follow it.
    Connect {
        connection: ConnectionId,
        host: String,
        port: u16,
        security: Security,
    },
    /// Sends data. The outcome arrives when the system has accepted all of it. If more than
    /// [`MOST_WAITING`] bytes would wait, the call fails and sends nothing.
    Send {
        connection: ConnectionId,
        data: Vec<u8>,
    },
    /// Closes a connection after the data of the earlier calls. Succeeds if it has already ended.
    Disconnect {
        connection: ConnectionId,
    },
    /// Reads a file from the folder of this plugin.
    Load {
        name: String,
    },
    /// Writes a whole file in the folder of this plugin. After a crash, it has the old or the new
    /// content. A name has at most 64 characters of `a-z`, `0-9`, `.`, `-` and `_`, and starts with
    /// a letter or a digit.
    Save {
        name: String,
        content: Vec<u8>,
    },
    /// Reads a file of a [`Project`]. No link in its path can lead out of the project, and its size
    /// is at most [`LARGEST_FILE`].
    ReadFile {
        path: String,
    },
    /// Returns the names of the files and folders in a folder of a [`Project`].
    ListFolder {
        path: String,
    },
    /// Runs a program without a terminal and without input. It gets the environment of its project, and
    /// then `variables`. The output arrives as [`ServiceEvent::Printed`], and the outcome after it. The
    /// program does not continue without the plugin.
    Start {
        program: Program,
        variables: Vec<(String, String)>,
    },
    /// Ends the program of a [`Call::Start`]. Its outcome follows.
    Stop {
        request: RequestId,
    },
    /// Runs a program in the terminal of the window, where the user sees its output and can stop it.
    RunInTerminal(Program),
}

/// The protection of a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Security {
    /// Everyone on the way can read and change the data.
    Plain,
    /// TLS with a certificate that the system trusts. A certificate with the SHA-256 `trusted` is
    /// also accepted, such as one that the owner of the server has made.
    Tls { trusted: Option<[u8; 32]> },
}

impl fmt::Debug for Call {
    /// Leaves out the data, which can contain a secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::LoadSecret { .. } => "LoadSecret",
            Self::SaveSecret { .. } => "SaveSecret",
            Self::DeleteSecret { .. } => "DeleteSecret",
            Self::Read { .. } => "Read",
            Self::Create { .. } => "Create",
            Self::Append { .. } => "Append",
            Self::Finish { .. } => "Finish",
            Self::Play { .. } => "Play",
            Self::StopPlayback => "StopPlayback",
            Self::Record => "Record",
            Self::StopRecording => "StopRecording",
            Self::Connect { .. } => "Connect",
            Self::Send { .. } => "Send",
            Self::Disconnect { .. } => "Disconnect",
            Self::Load { .. } => "Load",
            Self::Save { .. } => "Save",
            Self::ReadFile { .. } => "ReadFile",
            Self::ListFolder { .. } => "ListFolder",
            Self::Start { .. } => "Start",
            Self::Stop { .. } => "Stop",
            Self::RunInTerminal(_) => "RunInTerminal",
        })
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Done,
    /// A secret, or `None` if there is no such secret.
    Secret(Option<Vec<u8>>),
    /// A part of a file. It is empty at the end.
    Content(Vec<u8>),
    Created {
        file: FileId,
    },
    /// The path of a new file, for a message to the user.
    Finished {
        path: String,
    },
    /// The content of a file in the folder of the plugin, or `None` if there is no such file.
    Loaded(Option<Vec<u8>>),
    /// The names in a folder, in alphabetical order.
    Names(Vec<String>),
    /// The exit code of a program, or `None` if it is not known. After a signal, it is 128 and the
    /// number of the signal.
    Exited {
        code: Option<i32>,
    },
}

impl fmt::Debug for Outcome {
    /// Leaves out the data, which can contain a secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Done => f.write_str("Done"),
            Self::Secret(secret) => write!(f, "Secret({})", secret.is_some()),
            Self::Content(content) => write!(f, "Content({})", content.len()),
            Self::Created { file } => write!(f, "Created({})", file.0),
            Self::Finished { path } => write!(f, "Finished({path:?})"),
            Self::Loaded(content) => write!(f, "Loaded({:?})", content.as_ref().map(Vec::len)),
            Self::Names(names) => write!(f, "Names({})", names.len()),
            Self::Exited { code } => write!(f, "Exited({code:?})"),
        }
    }
}

/// The reason why a call failed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Problem {
    /// The manifest does not name this service.
    NotAllowed,
    /// A reason for the user.
    Failed(String),
    /// The system does not trust the certificate of a server. `certificate` is its SHA-256, and
    /// `reason` is for the user.
    Untrusted { certificate: [u8; 32], reason: String },
}

/// The reason for the user.
impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotAllowed => "The plugin is not allowed to do this",
            Self::Failed(reason) | Self::Untrusted { reason, .. } => reason,
        })
    }
}

/// An event of a service without a request.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServiceEvent {
    Recorded(Vec<i16>),
    /// Data from a server.
    Received {
        connection: ConnectionId,
        data: Vec<u8>,
    },
    /// A connection has ended. The reason is for the user, and `None` if the server has closed the
    /// connection.
    Disconnected {
        connection: ConnectionId,
        reason: Option<String>,
    },
    /// A part of the output of a [`Call::Start`]. It can end in the middle of a character.
    Printed {
        request: RequestId,
        stream: Stream,
        text: Vec<u8>,
    },
}

impl fmt::Debug for ServiceEvent {
    /// Leaves out the data, which can contain a secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Recorded(samples) => write!(f, "Recorded({})", samples.len()),
            Self::Received { connection, data } => {
                write!(f, "Received({}, {})", connection.0, data.len())
            }
            Self::Disconnected { connection, reason } => {
                write!(f, "Disconnected({}, {reason:?})", connection.0)
            }
            Self::Printed { request, stream, text } => {
                write!(f, "Printed({}, {stream:?}, {})", request.0, text.len())
            }
        }
    }
}

/// An output of a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stream {
    /// The standard output.
    Output,
    /// The standard error.
    Errors,
}

/// A program in a folder of a [`Project`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    /// One of the programs that the manifest names. The environment of the project takes precedence
    /// over `PATH`.
    pub name: String,
    pub arguments: Vec<String>,
    /// The folder where it starts.
    pub folder: String,
}

/// The project of the current file. The user trusts it, so that the plugin can read its files and run
/// programs in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    /// The top folder.
    pub folder: String,
    /// The current file, or the folder in a listing.
    pub path: String,
    /// The folder of the environment that the editor uses, such as `.venv`.
    pub environment: Option<String>,
}

/// A file that the user has selected for the plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opened {
    pub file: FileId,
    pub name: String,
    pub size: u64,
}
