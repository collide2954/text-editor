//! The messages between the window and the host.
//!
//! A message is its length as four bytes, lowest first, and then its fields in the postcard format.

use std::io::{self, ErrorKind, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use text_editor_text::Change;

pub const VERSION: u32 = 2;
pub const LONGEST_FRAME: u32 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FileId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub call: Call,
}

/// What the window asks for. `Hello` stays the first entry, so that any two versions can compare.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Call {
    Hello {
        version: u32,
    },
    Open {
        path: String,
    },
    Edit {
        file: FileId,
        change: Change,
    },
    Save {
        file: FileId,
        overwrite: bool,
    },
    Close {
        file: FileId,
    },
    /// Lets a plugin run its program.
    Allow {
        plugin: String,
    },
}

/// All that the host sends. `Reply` stays the first entry, so that any two versions can compare.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromHost {
    Reply(Reply),
    Event(Event),
}

/// What the host tells without a call for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// The colors of the lines from `first` on, in place of the `removed` lines that were there.
    /// They belong to the text after this many edits.
    Colors {
        file: FileId,
        edits: u64,
        first: usize,
        removed: usize,
        lines: Vec<Vec<Span>>,
    },
    /// What is wrong in the text after this many edits.
    Faults {
        file: FileId,
        edits: u64,
        faults: Vec<Fault>,
    },
    /// A plugin wants to run a program on the host for the first time.
    Asks {
        plugin: String,
        program: String,
    },
    Notice(String),
}

/// An error or a warning, from one position to before another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    pub start: usize,
    pub end: usize,
    pub is_error: bool,
    pub message: String,
}

/// A part of a line with one color, from one column to before another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start: u32,
    pub end: u32,
    pub kind: Kind,
}

/// What a part of a program is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Keyword,
    Type,
    Function,
    Text,
    Constant,
    Comment,
    Attribute,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub id: u64,
    pub result: Result<Answer, Problem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Answer {
    Hello { version: u32 },
    Opened { file: FileId, path: String, text: String },
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Problem {
    Version { host: u32 },
    NoHello,
    UnknownFile,
    UnknownPlugin,
    NotText,
    BadChange,
    ChangedOnDisk,
    System(String),
}

pub fn write(writer: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let body = postcard::to_stdvec(message).map_err(invalid)?;
    let length = u32::try_from(body.len()).ok().filter(|&length| length <= LONGEST_FRAME);
    let length = length.ok_or_else(|| invalid("the message is too long"))?;
    writer.write_all(&length.to_le_bytes())?;
    writer.write_all(&body)?;
    writer.flush()
}

/// Reads one message. The end of the connection between two messages is `None`.
pub fn read<T: DeserializeOwned>(reader: &mut impl Read) -> io::Result<Option<T>> {
    let mut length = [0; 4];
    let first = loop {
        match reader.read(&mut length) {
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            other => break other?,
        }
    };
    if first == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut length[first..])?;
    let length = u32::from_le_bytes(length);
    if length > LONGEST_FRAME {
        return Err(invalid("the message is too long"));
    }
    let mut body = Vec::new();
    reader.take(length.into()).read_to_end(&mut body)?;
    if body.len() < length as usize {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    postcard::from_bytes(&body).map(Some).map_err(invalid)
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}
