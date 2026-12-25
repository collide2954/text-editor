//! The messages between the window and the host.
//!
//! A message is its length as four bytes, lowest first, and then its fields in the postcard format.

use std::io::{self, ErrorKind, Read, Write};
use std::ops::Range;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use text_editor_text::Change;

pub const VERSION: u32 = 8;
pub const LONGEST_FRAME: u32 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FileId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TerminalId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub call: Call,
}

/// What the window asks for. `Hello` stays the first entry, so that any two versions can compare.
/// `Edit`, `Type`, `Resize` and `Run` get a reply only when they fail, and `Look` never gets one.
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
    /// Names all plugins of the window from now on. It comes before the first file.
    Plugins {
        active: Vec<PluginVersion>,
    },
    /// Brings a package that the host lacks.
    Package {
        bytes: Vec<u8>,
    },
    /// Lets a plugin run the programs that it asked for.
    Allow {
        plugin: String,
        programs: Vec<String>,
    },
    /// Asks which environments the project of a file has, such as those of Python.
    Environments {
        file: FileId,
    },
    /// Takes an environment for the project of a file from now on. Without a folder, it is again the
    /// first one that the project has.
    UseEnvironment {
        file: FileId,
        folder: Option<String>,
    },
    /// Looks at the open files and their repositories again. The host does this by itself for a
    /// file that it opens or saves, and after its own work with Git.
    Look,
    /// Adds the saved file to the next commit.
    Stage {
        file: FileId,
    },
    /// Makes a commit in the repository of a file.
    Commit {
        file: FileId,
        message: String,
    },
    /// Starts a shell in the folder of a file.
    StartTerminal {
        file: Option<FileId>,
        rows: u16,
        cells: u16,
    },
    Type {
        terminal: TerminalId,
        bytes: Vec<u8>,
    },
    Resize {
        terminal: TerminalId,
        rows: u16,
        cells: u16,
    },
    /// Runs code of a file with Python in a terminal, or in the one that started last: the text between
    /// two positions, or without any the cell or the line around them.
    Run {
        terminal: Option<TerminalId>,
        file: FileId,
        start: usize,
        end: usize,
    },
    /// Asks for the program that runs in a terminal besides the shell.
    Program {
        terminal: TerminalId,
    },
    /// Ends the shell of a terminal and what runs in it. `Ended` tells when it is done.
    EndTerminal {
        terminal: TerminalId,
    },
    /// Asks how the name before a position can go on.
    Complete {
        file: FileId,
        position: usize,
    },
    /// Asks for the changes that an entry of a list needs elsewhere in the file, such as an import.
    /// The window sends this before the edit that puts the entry into the text.
    Import {
        file: FileId,
        list: u64,
        entry: usize,
    },
    /// Asks where the name at a position is defined.
    Define {
        file: FileId,
        position: usize,
    },
    /// Asks what the name at a position is.
    Describe {
        file: FileId,
        position: usize,
    },
    Rename {
        file: FileId,
        position: usize,
        name: String,
    },
    /// Asks for the changes that put a file into its usual form.
    Format {
        file: FileId,
    },
}

/// One version of a plugin, with the SHA-256 of its package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginVersion {
    pub id: String,
    pub version: String,
    pub sha256: [u8; 32],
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
    /// What one of the language servers of a file finds wrong in the text after this many edits. It
    /// takes the place of what the same server told before.
    Faults {
        file: FileId,
        /// The place of the server in the list of its plugin.
        server: usize,
        edits: u64,
        faults: Vec<Fault>,
    },
    /// How an open file is on the disk.
    Kept {
        file: FileId,
        has_windows_line_ends: bool,
        is_read_only: bool,
    },
    /// The branch of the repository of a file, or the short name of a commit without a branch.
    Branch {
        file: FileId,
        branch: Option<String>,
    },
    /// How the text after this many edits differs from the staged one, in the order of the lines.
    /// Without a staged text, nothing differs.
    Differences {
        file: FileId,
        edits: u64,
        differences: Vec<Difference>,
    },
    /// What the plugin that takes a file tells about its language.
    Language {
        file: FileId,
        language: Option<Language>,
    },
    /// A plugin wants to run programs on the host for the first time.
    Asks {
        plugin: String,
        /// What the user calls the plugin.
        name: String,
        /// Each program as the user reads it.
        programs: Vec<String>,
    },
    Terminal {
        terminal: TerminalId,
        grid: Grid,
    },
    /// The shell of a terminal has ended.
    Ended {
        terminal: TerminalId,
    },
    Notice(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Language {
    pub name: String,
    /// Whether the plugin runs code of the file.
    pub runs_code: bool,
}

/// Lines that are in the place of others. Without old lines they are new. Without new ones, the old
/// lines were deleted before the line at the start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Difference {
    pub lines: Range<usize>,
    /// The number of old lines.
    pub removed: usize,
}

/// One way to go on with a name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub label: String,
    /// The type or the module, for the eye only.
    pub detail: String,
    /// What the typed letters are compared with.
    pub filter: String,
    /// The part of the text that the entry replaces.
    pub range: Range<usize>,
    pub text: String,
    /// The places in the new text that the user fills in, in their order, from its start. The last
    /// one is where the cursor ends.
    pub stops: Vec<Range<usize>>,
}

/// A position in a file, which can be one that is not open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spot {
    /// The path as `Opened` gives it.
    pub path: String,
    pub position: usize,
}

/// A change of a file, which can be one that is not open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    /// The path as `Opened` gives it.
    pub path: String,
    pub change: Change,
}

/// What a terminal shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grid {
    pub rows: Vec<Vec<Run>>,
    /// The row and the cell of the cursor.
    pub cursor: Option<(u16, u16)>,
    /// The program wants the other codes for the arrow keys.
    pub has_application_arrows: bool,
    /// The program wants marks around a pasted text.
    pub has_bracketed_paste: bool,
}

/// Letters next to each other that look the same.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub cell: u16,
    pub text: String,
    pub width: u16,
    pub fore: Hue,
    pub back: Hue,
    pub is_bold: bool,
}

/// A color of a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hue {
    /// The color of plain text.
    Text,
    /// The color behind plain text.
    Page,
    Index(u8),
    Rgb(u8, u8, u8),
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

/// Positions in an answer belong to the text at the time of the call. In a file that is not open they
/// belong to the text on the disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Answer {
    Hello {
        version: u32,
    },
    Opened {
        file: FileId,
        path: String,
        text: String,
    },
    /// The packages that the host does not have, by their SHA-256.
    Lacking(Vec<[u8; 32]>),
    Committed {
        summary: String,
    },
    Terminal {
        terminal: TerminalId,
    },
    /// The name of the program in a terminal, if one runs.
    Program(Option<String>),
    Entries {
        list: u64,
        entries: Vec<Entry>,
    },
    Spots(Vec<Spot>),
    /// The line with the name and its type, and the full documentation.
    Description {
        title: String,
        text: String,
    },
    Change(Change),
    Changes(Vec<FileChange>),
    /// The environments for a project, with the one that counts first. Without any, the programs of
    /// the path count.
    Environments {
        /// Each from the folder of the project, if it is in there.
        folders: Vec<String>,
        /// Whether the user has chosen the first one.
        is_chosen: bool,
    },
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Problem {
    Version {
        host: u32,
    },
    NoHello,
    UnknownFile,
    UnknownPlugin,
    UnknownTerminal,
    /// No plugin runs code, so there are no environments.
    NoInterpreter,
    /// There is nothing to run at the cursor or in the selection.
    NoCode,
    /// The line is the start of a block.
    PartOfCode,
    /// The folder has no environment.
    NoEnvironment {
        folder: String,
    },
    /// No language server runs for the file, or it is not ready yet.
    NoServer,
    /// The text changed before the language server had an answer.
    Outdated,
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
