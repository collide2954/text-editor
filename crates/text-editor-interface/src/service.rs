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
}

/// An event of a service without a request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServiceEvent {
    Recorded(Vec<i16>),
}

/// A file that the user has selected for the plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opened {
    pub file: FileId,
    pub name: String,
    pub size: u64,
}
