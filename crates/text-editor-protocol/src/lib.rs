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
/// `Edit`, `Type` and `Resize` get a reply only when they fail, and `Look` never gets one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Call {
    Hello {
        version: u32,
    },
    Open {
        path: String,
    },
    /// Opens a file again at the path that it has after a move. The new file starts with the text
    /// that was last read or written, and a newer one on the disk still needs a question.
    Reopen {
        file: FileId,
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
    /// Lets a plugin run a program.
    Allow {
        plugin: String,
        program: String,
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
    /// Asks for the program that runs in a terminal besides the shell.
    Program {
        terminal: TerminalId,
    },
    /// Types a command into a shell and runs it in the folder of a file.
    Run {
        terminal: TerminalId,
        file: FileId,
        /// The program and the words after it.
        words: Vec<String>,
    },
    /// Asks for the path of a file that a program in a terminal has named.
    Locate {
        terminal: TerminalId,
        path: String,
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
    /// Asks for the command that runs the test at a position of a file, or all tests in its folder.
    Test {
        file: FileId,
        position: Option<usize>,
    },
    /// Asks for the changes that put a file into its usual form. With wrong imports the answer can
    /// be `Imports`. The window then asks again without them for the form of the new text.
    Format {
        file: FileId,
        imports: bool,
    },
    /// Asks what is in a folder. `Open` does the same for the path of a folder.
    List {
        path: String,
    },
    /// Asks for the start of a text file, or for what is in a folder. The file does not open, so no
    /// language server hears of it.
    Read {
        path: String,
    },
    /// Asks how Git sees what is in a folder and in the folders below it.
    Standings {
        folder: String,
    },
    /// Asks for the steps of a work on files, or for what is in its way. This changes nothing.
    Plan {
        work: Work,
    },
    /// Does the steps of a plan, while other calls go on.
    Work {
        steps: Vec<Step>,
    },
    /// Takes a whole work back by its number.
    TakeBack {
        work: u64,
    },
}

/// Work on files and folders. The host never replaces a file with it, and never deletes one for good.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Work {
    /// Copies into a folder that is there, or one path to a new name.
    Copy {
        paths: Vec<String>,
        to: String,
    },
    Move {
        paths: Vec<String>,
        to: String,
    },
    /// Gives each path a new name in its folder. Two of them can change places.
    Rename {
        names: Vec<(String, String)>,
    },
    /// Puts the paths into the recycle bin.
    Delete {
        paths: Vec<String>,
    },
    MakeFolder {
        path: String,
    },
}

/// One change of a work, with full paths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Copy { from: String, to: String },
    Move { from: String, to: String },
    Delete { path: String },
    MakeFolder { path: String },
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
    /// What is wrong in the text after this many edits.
    Faults {
        file: FileId,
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
    /// A plugin wants to run a program on the host for the first time.
    Asks {
        plugin: String,
        /// What the user calls the plugin.
        name: String,
        program: String,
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
    /// The sign that starts a comment until the end of the line.
    pub comment: Option<String>,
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

/// A folder and all that is in it, in no order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    /// The full path, without links.
    pub path: String,
    pub items: Vec<Item>,
}

/// A file or a folder in its folder, as `ls -l` tells it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub name: String,
    pub kind: ItemKind,
    /// The rights, such as `-rw-r--r--`.
    pub mode: String,
    pub links: u64,
    /// On Windows, the owner and the group are empty.
    pub owner: String,
    pub group: String,
    /// The number of bytes.
    pub size: u64,
    /// The time of the last change, in seconds since 1970.
    pub changed: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    File,
    Folder,
    Link {
        target: String,
        is_folder: bool,
    },
    /// Something else, such as a device.
    Other,
}

/// How Git sees a file, or a folder with all that is in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    /// The path from the listed folder, with `/` between its parts. It is empty for the folder itself.
    pub path: String,
    /// The two letters of `git status --short`: first what is staged, then what is not. `??` is
    /// new, and `!!` is ignored.
    pub signs: [char; 2],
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
    /// What corrects the imports of a file.
    Imports(Change),
    Changes(Vec<FileChange>),
    Folder(Folder),
    /// The branch, and only what differs from the last commit. Without a repository, both are
    /// empty.
    Standings {
        branch: Option<String>,
        standings: Vec<Standing>,
    },
    /// The start of a text.
    Text(String),
    Plan(Vec<Step>),
    /// A work has ended. It can have a problem, and then a part of it is done.
    Worked {
        work: u64,
        problem: Option<String>,
    },
    /// The path as `Opened` gives it.
    Path(String),
    /// A program and the words after it.
    Command(Vec<String>),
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
    /// The user has to allow the program of a plugin first.
    NotAllowed {
        plugin: String,
        /// What the user calls the plugin.
        name: String,
        program: String,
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
