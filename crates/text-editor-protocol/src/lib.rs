//! The protocol between the window and the host.
//!
//! Each message has a length prefix, a little-endian `u32`, and a body in the postcard format.

mod branches;
mod found;
mod log;
mod repository;
mod stash;
mod stopped;

use std::io::{self, ErrorKind, Read, Write};
use std::ops::Range;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use text_editor_text::{Change, Tags};

pub use branches::{Branch, Branched, Branches, DeletedBranch, Start, Switch};
pub use found::{FoundFile, FoundPart};
pub use log::{Commit, Committer, Log, WholeCommit};
pub use repository::{
    Area, ChangeState, ChangedFile, ChosenPart, Combination, Combine, Combined, CommitContent,
    Diff, Discard, Draft, GitStep, Hunk, HunkLine, HunkLineKind, LastCommit, Push, RemoteBranch,
    Remotes, Repository, StageAct, Target, Upstream, can_force,
};
pub use stash::{Stash, StashStep, Stashed};
pub use stopped::{Resumed, StepKind, StopAct, Stopped};

pub const VERSION: u32 = 29;
pub const LONGEST_FRAME: u32 = 256 * 1024 * 1024;
/// The maximum size of a file in bytes. The file and its path must fit into one message.
pub const LONGEST_FILE: u32 = LONGEST_FRAME - 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FileId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TerminalId(pub u32);

/// A run of a language server. A restarted server has a new ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ServerId(pub u32);

/// A folder with files that can contain code. The host starts a program that can run this code only
/// after the user has trusted the folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub folder: String,
    /// Whether the project includes the subfolders. A file without a project has only its own
    /// folder.
    pub has_subfolders: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub call: Call,
}

/// A request from the window. `Hello` stays the first variant, so that any two versions of the
/// protocol can exchange their version numbers. `Edit`, `Type` and `Resize` get a reply only when
/// they fail. `Look`, `ToPlugin`, `OpenForPlugin` and `StopPlugin` never get one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Call {
    Hello {
        version: u32,
    },
    /// Sets the first ID for files, terminals and language servers, so that the IDs of an earlier host
    /// stay unused.
    NumberFrom {
        first: u32,
    },
    Open {
        path: String,
    },
    /// Reopens a file at its new path after a move. The new file starts with the content that was
    /// last read from the disk or written to it. If the disk has another version, the next save
    /// still fails with `ChangedOnDisk`.
    Reopen {
        file: FileId,
        path: String,
    },
    Edit {
        file: FileId,
        change: Change,
    },
    /// Replaces the text of a file after the host refused an edit with `OutOfSync`. `edits` is the
    /// number of edits that the window has made in the file, and the host continues from it.
    Replace {
        file: FileId,
        text: String,
        edits: u64,
    },
    /// Reads a file from the disk again, and answers with its `Text`. The document does not change,
    /// because an edit could be on its way. The window applies the difference and sends it as an
    /// ordinary `Edit`. If this is the next edit, the host accepts the content that it read as the
    /// known version of the file. Otherwise the next save still fails with `ChangedOnDisk`.
    Reload {
        file: FileId,
    },
    Save {
        file: FileId,
        overwrite: bool,
    },
    /// Writes a document to another path, and opens it there with the line endings of `file`. The host
    /// creates missing folders. The old file does not change, and stays open until `Close`. If the
    /// path is the one of `file`, this is an ordinary save, and the answer is `Done`.
    SaveAs {
        file: Option<FileId>,
        path: String,
        text: String,
        overwrite: bool,
    },
    Close {
        file: FileId,
    },
    /// Replaces the list of active plugins. The window sends it before it opens the first file.
    Plugins {
        active: Vec<PluginVersion>,
    },
    /// Sends a plugin package that the host reported as `Lacking`.
    Package {
        bytes: Vec<u8>,
    },
    /// Allows a plugin to run programs, each with its arguments.
    Allow {
        plugin: String,
        programs: Vec<String>,
    },
    /// Trusts a folder, so that programs can run the code in its files. The answer has its full path.
    Trust {
        project: Project,
    },
    /// Checks the state of every open file on the disk and in Git again. The host also does this
    /// without a request, for a file that it opens or saves and after its own Git operations.
    Look,
    /// Stages the saved version of a file.
    Stage {
        file: FileId,
    },
    /// Commits the staged changes in the repository of a file.
    Commit {
        file: FileId,
        message: String,
    },
    /// Starts a shell in a folder. Without one, it starts in the folder of the file or in the home
    /// folder.
    StartTerminal {
        file: Option<FileId>,
        folder: Option<String>,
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
    /// Requests the name of the program that the shell of a terminal is running.
    Program {
        terminal: TerminalId,
    },
    /// Requests the text of the scrollback and the screen of a terminal. The host joins the rows of
    /// a wrapped line, and removes trailing spaces and the blank lines at the end.
    Scrollback {
        terminal: TerminalId,
    },
    /// Runs a command in a folder. The host sends the command line to the shell of the terminal as
    /// input.
    Run {
        terminal: TerminalId,
        folder: String,
        /// The program and its arguments.
        words: Vec<String>,
    },
    /// Requests the code of a file in a range, or without a selection the cell or the line at the
    /// cursor.
    Code {
        file: FileId,
        start: usize,
        end: usize,
    },
    /// Runs code with the interpreter in a terminal, and starts the interpreter first if only the
    /// shell runs.
    RunCode {
        terminal: TerminalId,
        code: Code,
    },
    /// Requests the environments that the project of a file can use, such as those of Pixi.
    Environments {
        file: FileId,
    },
    /// Selects the environment for the project of a file. Without a folder, the project uses the
    /// first one that it has. The answer has the environments in their new order.
    UseEnvironment {
        file: FileId,
        folder: Option<String>,
    },
    /// Resolves a file path in the output of a terminal to the full path.
    Locate {
        terminal: TerminalId,
        path: String,
    },
    /// Ends the shell of a terminal and the programs in it. The host sends `Ended` afterwards.
    EndTerminal {
        terminal: TerminalId,
    },
    /// Requests the completions of the name before a position.
    Complete {
        file: FileId,
        position: usize,
    },
    /// Requests the additional edits of a completion elsewhere in the file, such as an import. The
    /// window sends this before the edit that inserts the completion.
    Import {
        file: FileId,
        list: u64,
        entry: usize,
    },
    /// Requests the definitions of the name at a position.
    Define {
        file: FileId,
        position: usize,
    },
    /// Requests the type and the documentation of the name at a position.
    Describe {
        file: FileId,
        position: usize,
    },
    Rename {
        file: FileId,
        position: usize,
        name: String,
    },
    /// Requests the code actions for a range, such as the fixes of its errors and refactorings.
    Actions {
        file: FileId,
        range: Range<usize>,
    },
    /// Requests every use of the name at a position, with its definition.
    References {
        file: FileId,
        position: usize,
    },
    /// Requests the symbols of a file, such as its functions and types.
    Symbols {
        file: FileId,
    },
    /// Requests the symbols that match a query, from the project of a file.
    ProjectSymbols {
        file: FileId,
        query: String,
    },
    /// Requests the syntax nodes around each position.
    SyntaxNodes {
        file: FileId,
        positions: Vec<usize>,
    },
    /// Requests the signature of the call around a position.
    Signature {
        file: FileId,
        position: usize,
    },
    /// Requests the edits of a code action from the last list. The list is outdated after an edit of
    /// any file.
    Act {
        file: FileId,
        action: ActionId,
    },
    /// Requests the highlights of code in the language of a file, which does not have to be open.
    Color {
        path: String,
        code: Vec<String>,
    },
    /// Requests the command that runs the test at a position. Without a position, the command runs
    /// every test in the folder of the file.
    Test {
        file: FileId,
        position: Option<usize>,
    },
    /// Requests the edits that format a file. With `imports`, the answer can be `Imports`, with
    /// the edits that correct the imports. The window applies them and then requests formatting
    /// without `imports`.
    Format {
        file: FileId,
        imports: bool,
    },
    /// Requests the contents of a folder. `Open` does the same for the path of a folder.
    List {
        path: String,
    },
    /// Requests the start of a text file, or the contents of a folder, for a preview. The host does
    /// not open the file, so no language server receives it.
    Read {
        path: String,
    },
    /// Requests the Git status of the files in a folder and its subfolders.
    Standings {
        folder: String,
    },
    /// Requests the steps of a file operation, or the error that prevents it. This changes nothing.
    Plan {
        work: Work,
    },
    /// Runs the steps of a plan. The host handles other requests in the meantime.
    Work {
        steps: Vec<Step>,
    },
    /// Undoes a whole file operation by its number.
    TakeBack {
        work: u64,
    },
    /// Connects this window to the code of a plugin, and starts the code if it is not running. Another
    /// window loses its connection to it.
    StartPlugin {
        plugin: String,
        /// The name of the time zone of the user.
        zone: String,
        /// The width of the window in cells.
        width: u16,
    },
    /// Allows the code of a plugin to use parts of the system, with their names in the manifest.
    AllowRights {
        plugin: String,
        rights: Vec<String>,
    },
    /// Sends a message of the plugin interface.
    ToPlugin {
        plugin: String,
        message: Vec<u8>,
    },
    /// Answers a question of a plugin with a file or a folder. The plugin gets access to this file
    /// only, or can read the files in the folder from then on.
    OpenForPlugin {
        plugin: String,
        question: u32,
        path: String,
        is_folder: bool,
    },
    /// Ends the code of a plugin and its connections.
    StopPlugin {
        plugin: String,
    },
    /// Requests the project of a file or folder for the code of a plugin.
    ProjectFor {
        plugin: String,
        path: String,
    },
    /// Requests the state of the repository around a folder, with the diffs of some files.
    Repository {
        folder: String,
        open: Vec<(Area, String)>,
    },
    /// Stages or discards parts of the changes in a repository, or takes them out of the staged ones.
    /// If one of them differs from what the window shows, the host changes nothing and answers with
    /// `Outdated`.
    Arrange {
        folder: String,
        act: StageAct,
        parts: Vec<ChosenPart>,
    },
    /// Requests what a commit in a repository would contain.
    Draft {
        folder: String,
        content: CommitContent,
    },
    /// Commits what the `Draft` with this `id` contains, or answers with `Outdated` if the content is
    /// another one now.
    CommitDraft {
        folder: String,
        content: CommitContent,
        id: u64,
        message: String,
    },
    /// Runs a step in the repository of a folder.
    Git {
        folder: String,
        step: GitStep,
    },
    /// Stops a step that talks to a server. `call` is the ID of its request, whose answer is then
    /// `Problem::Stopped`. This call does not get an answer of its own.
    StopGit {
        call: u64,
    },
    /// Requests the files of the project that a folder is in. With `all`, the answer includes those that
    /// Git ignores.
    ProjectFiles {
        folder: String,
        all: bool,
    },
    /// Searches the files of the project that a folder is in, with their unsaved changes. The next search
    /// stops this one, whose answer is then `Problem::Stopped`.
    Search {
        folder: String,
        input: String,
        is_regex: bool,
        all: bool,
    },
}

/// An operation on files and folders. It never overwrites an existing file, and never deletes one
/// permanently.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Work {
    /// Copies the paths into an existing folder, or copies a single path to a new name.
    Copy {
        paths: Vec<String>,
        to: String,
    },
    Move {
        paths: Vec<String>,
        to: String,
    },
    /// Renames each path within its folder. Two paths can swap their names.
    Rename {
        names: Vec<(String, String)>,
    },
    /// Moves the paths to the recycle bin.
    Delete {
        paths: Vec<String>,
    },
    MakeFolder {
        path: String,
    },
}

/// One step of a file operation, with full paths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Copy { from: String, to: String },
    Move { from: String, to: String },
    Delete { path: String },
    MakeFolder { path: String },
}

/// One version of a plugin, with the SHA-256 of its package.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginVersion {
    pub id: String,
    pub version: String,
    pub sha256: [u8; 32],
    /// The path of the file on the computer of the window, if the plugin is not installed. It does
    /// not share the approvals of an installed plugin with the same ID.
    pub file: Option<String>,
}

/// A message from the host. `Reply` stays the first variant, so that any two versions of the
/// protocol can exchange their version numbers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromHost {
    Reply(Reply),
    Event(Event),
}

/// A message that the host sends without a request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    /// The highlighting of the lines from `first` on, which replaces that of `removed` old lines.
    /// It belongs to the document after `edits` edits.
    Colors {
        file: FileId,
        edits: u64,
        first: usize,
        removed: usize,
        lines: Vec<Vec<Span>>,
    },
    /// The errors and warnings of one language server in the document after `edits` edits.
    Faults {
        file: FileId,
        /// The index of the server in the manifest of the plugin.
        index: usize,
        edits: u64,
        faults: Vec<Fault>,
    },
    /// The state of an open file on the disk.
    Kept {
        file: FileId,
        has_windows_line_ends: bool,
        is_read_only: bool,
    },
    /// Another program has changed or deleted an open file. The host sends this once for each
    /// change that differs from the content that was last read or written.
    DiskChanged {
        file: FileId,
        is_gone: bool,
    },
    /// An opened file does not exist yet. `folder` is the path of its folder if that is missing too,
    /// in which case the first save creates it.
    New {
        file: FileId,
        folder: Option<String>,
    },
    /// The current branch in the repository of a file, or the abbreviated commit hash if `HEAD` is
    /// detached.
    Branch {
        file: FileId,
        branch: Option<String>,
    },
    /// The differences between the staged version and the document after `edits` edits, in line
    /// order. Without a staged version, the list is empty.
    Differences {
        file: FileId,
        edits: u64,
        differences: Vec<Difference>,
    },
    /// The language of a file, or `None` if no plugin supports the file.
    Language {
        file: FileId,
        language: Option<Language>,
    },
    /// The program of a language server for a file, and the server or the reason why it is off. The
    /// host sends this for each language server of the plugin.
    Service {
        file: FileId,
        /// The index of the server in the manifest of the plugin.
        index: usize,
        program: String,
        service: Service,
    },
    /// The state of a language server after each change. A new server is starting.
    ServerState {
        server: ServerId,
        state: ServerState,
    },
    /// The language servers of a plugin cannot start until the user allows their programs.
    Asks {
        plugin: String,
        /// The display name of the plugin.
        name: String,
        /// The programs with their arguments.
        programs: Vec<String>,
    },
    /// A language server cannot start until the user trusts its project.
    AsksTrust {
        project: Project,
        program: String,
    },
    Terminal {
        terminal: TerminalId,
        grid: Grid,
    },
    /// The shell of a terminal has exited.
    Ended {
        terminal: TerminalId,
    },
    /// The code of a plugin is running without a window. The host sends this at the start of a window.
    PluginWaits {
        plugin: String,
    },
    /// A message of the plugin interface.
    FromPlugin {
        plugin: String,
        message: Vec<u8>,
    },
    /// The code of a plugin has ended, or another window uses it now.
    PluginEnded {
        plugin: String,
        reason: String,
    },
    Notice(String),
}

/// The language server for a file, or the reason why it is off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Service {
    Server(ServerId),
    /// The user has not allowed the program.
    NotAllowed,
    /// The user does not trust the project.
    NotTrusted,
    /// The server ended too often and stays off.
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerState {
    /// The server has not responded to `initialize` yet.
    Starting,
    /// The server is reading the project, so its results are incomplete.
    Loading,
    Ready,
    /// The program is missing, or ended unexpectedly.
    Ended,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Language {
    pub name: String,
    /// The line comment prefix, such as `//`, or the start of a block comment.
    pub comment: Option<String>,
    /// The end of a block comment, for a language without line comments.
    pub comment_end: Option<String>,
    /// The indentation unit, which is a tab or some spaces.
    pub indent: Option<String>,
    /// The last character of a line before an indented block, if the language does not have brackets
    /// around its blocks.
    pub block: Option<char>,
    /// The last words of a line before an indented text.
    pub block_text: Vec<String>,
    /// The sign of a list item, whose lines are indented like the text after the sign.
    pub item: Option<char>,
    /// Whether the files are prose, whose long lines are wrapped.
    pub is_prose: bool,
    /// The syntax of the tags, if the language has some.
    pub tags: Option<Tags>,
}

/// Code from a file, with the data that the host needs to run it in a terminal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Code {
    pub text: String,
    /// The number of lines before the code in its file.
    pub line: usize,
    /// The path of the file, for the error messages.
    pub path: String,
    /// The ID of the plugin that has the interpreter.
    pub plugin: String,
    /// The path or the name of the interpreter.
    pub interpreter: String,
}

/// A hunk of a diff. If `removed` is 0, the lines were added. If `lines` is empty, the old lines
/// were deleted before the line `lines.start`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Difference {
    pub lines: Range<usize>,
    /// The number of old lines that the hunk replaces.
    pub removed: usize,
}

/// A completion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub label: String,
    /// The type or the module, only for display.
    pub detail: String,
    /// The string that the input is matched against.
    pub filter: String,
    /// The range of the document that `text` replaces.
    pub range: Range<usize>,
    pub text: String,
    /// The tab stops in the order of `TAB`, as character offsets in `text`. The last one is the
    /// final position of the cursor.
    pub stops: Vec<Range<usize>>,
}

/// A use of a name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reference {
    pub spot: Spot,
    /// The number of its line, from 0.
    pub line: usize,
    /// The content of its line, without the indentation.
    pub text: String,
}

/// A named part of a file, such as a function or a type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    /// The kind as a word, such as `function`. It can be empty.
    pub kind: String,
    /// The name of the symbol around this one. It can be empty.
    pub container: String,
    pub spot: Spot,
    /// The number of its line, from 0.
    pub line: usize,
}

/// The signature of a called function.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    pub label: String,
    /// The characters of the current parameter in the label. The range is empty if the function
    /// does not have this parameter.
    pub parameter: Range<usize>,
}

/// A code action, which changes one or more files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub id: ActionId,
    pub title: String,
    pub kind: ActionKind,
}

/// The identifier of a code action in the last list of its language server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionId {
    /// The index of the server in the manifest of its plugin.
    pub server: usize,
    pub list: u64,
    pub entry: usize,
}

/// The kind of a code action, in the order of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ActionKind {
    /// Fixes an error or a warning.
    Fix,
    Rewrite,
    Extract,
    Inline,
    /// Another refactoring.
    Refactor,
    /// Changes the whole file, such as its imports.
    Source,
}

/// A position in a file, which does not have to be open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spot {
    /// The path, in the same form as in `Opened`.
    pub path: String,
    pub position: usize,
}

/// A change to a file, which does not have to be open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    /// The path, in the same form as in `Opened`.
    pub path: String,
    pub change: Change,
}

/// A folder and its contents, in no particular order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    /// The full path, with all symbolic links resolved.
    pub path: String,
    pub items: Vec<Item>,
}

/// A file or a folder in a listing, with the columns of `ls -l`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub name: String,
    pub kind: ItemKind,
    /// The type and the permissions, such as `-rw-r--r--`.
    pub mode: String,
    pub links: u64,
    /// On Windows, the owner and the group are empty.
    pub owner: String,
    pub group: String,
    /// The size in bytes.
    pub size: u64,
    /// The modification time, in seconds since the Unix epoch.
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
    /// Another file type, such as a device.
    Other,
}

/// The Git status of a file, or of a folder with all its contents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    /// The path relative to the listed folder, with `/` as the separator. It is empty for the
    /// folder itself.
    pub path: String,
    /// The two status codes of `git status --short`, for the index and for the working tree. `??`
    /// is an untracked file, and `!!` is an ignored one.
    pub signs: [char; 2],
}

/// The state of the lines above the screen of a terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scrollback {
    #[default]
    Empty,
    HasLines,
    /// The program uses the alternate screen, as `vim` and `less` do. It has only the lines of the
    /// screen.
    AlternateScreen,
}

/// The screen of a terminal.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grid {
    pub rows: Vec<Vec<Run>>,
    /// The row and the column of the cursor, or `None` if the cursor is hidden.
    pub cursor: Option<(u16, u16)>,
    /// Whether the program turned on application cursor mode, which changes the codes of the arrow
    /// keys.
    pub has_application_arrows: bool,
    /// Whether the program turned on bracketed paste.
    pub has_bracketed_paste: bool,
    pub scrollback: Scrollback,
}

/// Adjacent characters with the same style.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub cell: u16,
    pub text: String,
    pub width: u16,
    pub fore: Hue,
    pub back: Hue,
    pub is_bold: bool,
}

/// A color in a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hue {
    /// The default foreground color.
    Text,
    /// The default background color.
    Page,
    Index(u8),
    Rgb(u8, u8, u8),
}

/// An error or a warning in the range `start..end` of the document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    pub start: usize,
    pub end: usize,
    pub is_error: bool,
    pub message: String,
}

/// A part of a documentation, which is one line. The window wraps it. An empty one divides two
/// others.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Passage {
    pub text: String,
    pub form: Form,
    /// The columns of names and of other code in a passage of the form `Text`.
    pub names: Vec<Range<usize>>,
}

/// The form of a passage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Form {
    /// A paragraph or an item of a list.
    #[default]
    Text,
    Heading,
    /// A line of an example.
    Code,
}

/// A highlighted part of a line, in the columns `start..end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start: u32,
    pub end: u32,
    pub kind: Kind,
}

/// The syntax category of a span.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Keyword,
    Type,
    Function,
    Text,
    Constant,
    Comment,
    Attribute,
    /// The name in a tag of HTML or JSX.
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub id: u64,
    pub result: Result<Answer, Problem>,
}

/// The result of a successful request. Its positions refer to the document at the time of the
/// request, or to the content on the disk if the file is not open.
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
    /// The SHA-256 of each active package that the host does not have.
    Lacking(Vec<[u8; 32]>),
    Committed {
        summary: String,
    },
    Terminal {
        terminal: TerminalId,
    },
    /// The name of the program that runs in a terminal, or `None` if only the shell runs.
    Program(Option<String>),
    Entries {
        list: u64,
        entries: Vec<Entry>,
    },
    Spots(Vec<Spot>),
    /// The line with the name and its type as the title, and the full documentation.
    Description {
        title: String,
        text: Vec<Passage>,
    },
    /// The highlights of each line of each piece of code.
    Colors(Vec<Vec<Vec<Span>>>),
    Change(Change),
    /// The edits that correct the imports of a file.
    Imports(Change),
    Changes(Vec<FileChange>),
    /// `None` if the position is not in a call.
    Signature(Option<Signature>),
    Actions(Vec<Action>),
    References(Vec<Reference>),
    /// The symbols of a file in their order there, or those of a project with the best match first.
    Symbols {
        /// The project folder of the language server.
        root: String,
        symbols: Vec<Symbol>,
    },
    /// The nodes around each position, from the innermost to the outermost.
    SyntaxNodes(Vec<Vec<Range<usize>>>),
    Folder(Folder),
    /// The current branch, and the files that differ from the last commit, including untracked and
    /// ignored ones. Without a repository, both are empty.
    Standings {
        branch: Option<String>,
        standings: Vec<Standing>,
    },
    /// The start of a text file for a preview, the whole content for `Reload`, or the text of a
    /// terminal.
    Text(String),
    Plan(Vec<Step>),
    /// The number of a finished file operation. With a `problem`, only some of its steps are done.
    Worked {
        work: u64,
        problem: Option<String>,
    },
    /// The path, in the same form as in `Opened`.
    Path(String),
    /// A program and its arguments.
    Command(Vec<String>),
    Code(Code),
    /// The environments of a project, in order of priority. Without any, the project uses the
    /// programs in `PATH`.
    Environments {
        /// The folders, relative to the folder of the project if they are in it.
        folders: Vec<String>,
        /// Whether the user has selected the first one.
        is_chosen: bool,
    },
    Done,
    /// The project of a file or folder. The user trusts it.
    Project {
        /// The top folder.
        folder: String,
        /// The full path of the file or folder.
        path: String,
        /// The folder of the environment in use.
        environment: Option<String>,
    },
    Repository(Box<Repository>),
    Draft(Draft),
    /// The ID of the changes that `Arrange` has discarded.
    Discarded {
        id: String,
    },
    LastDiscard(Option<Discard>),
    /// The files whose discarded changes are back, relative to the top folder.
    Restored {
        paths: Vec<String>,
    },
    Remotes(Box<Remotes>),
    Pushed {
        /// Whether the server had all commits already.
        is_same: bool,
        /// The output of Git and the server.
        output: String,
    },
    Fetched {
        /// The branches with new commits, and the new ones, such as `origin/main`.
        changed: Vec<String>,
        /// The last commit of the branch in `FetchBranch`.
        commit: Option<String>,
        output: String,
    },
    Combined(Combined),
    Branches(Box<Branches>),
    Branched(Branched),
    Log(Box<Log>),
    Commit(Box<WholeCommit>),
    Stashed(Stashed),
    Resumed {
        done: Resumed,
        /// The copy of the changes that an abort or a skip has discarded, if there were any.
        kept: Option<Discard>,
    },
    ProjectFiles {
        /// The top folder of the project.
        root: String,
        /// The paths relative to it, with `/` as the separator, in alphabetical order.
        paths: Vec<String>,
        /// Whether the project has more files than the list.
        is_cut: bool,
    },
    Found {
        /// The top folder of the project.
        root: String,
        /// The files with matches in alphabetical order.
        files: Vec<FoundFile>,
        /// Whether the project has more matches than the list.
        is_cut: bool,
    },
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
    /// The user has not allowed these programs of the plugin yet.
    NotAllowed {
        plugin: String,
        /// The display name of the plugin.
        name: String,
        programs: Vec<String>,
    },
    /// The user has not allowed the code of the plugin to use these parts of the system yet.
    RightsMissing {
        plugin: String,
        /// The display name of the plugin.
        name: String,
        rights: Vec<String>,
    },
    /// The user has not trusted the project yet, and the program can run its code.
    NotTrusted {
        project: Project,
        program: String,
    },
    /// No plugin with an interpreter supports the file.
    NoInterpreter,
    /// The selection, the cell or the line does not contain code.
    NoCode,
    /// The line only starts a block, such as `if a:`.
    PartOfCode,
    /// The folder is not an environment.
    NoEnvironment {
        folder: String,
    },
    /// No language server runs for the file, or it is not ready yet.
    NoServer,
    /// The document changed before the language server answered, or the answer took too long. For a
    /// change in a repository, the window shows an older state.
    Outdated,
    NotText,
    BadChange,
    /// The host refused an edit of this file, so its text differs from the one in the window. It also
    /// refuses to save the file until the window sends `Replace`.
    OutOfSync {
        file: FileId,
    },
    ChangedOnDisk,
    /// The path of a `SaveAs` without `overwrite` already exists.
    Exists,
    /// The user has stopped a step that talks to a server.
    Stopped,
    GitFailed {
        /// One line with the step that has failed, and the cause.
        reason: String,
        /// More lines about it, mostly the output of Git, its hooks and the server.
        output: String,
        /// Whether the reason is enough, so that the user does not need the output.
        is_clear: bool,
    },
    System(String),
}

/// Returns the body of a message.
pub fn encode(message: &impl Serialize) -> io::Result<Vec<u8>> {
    postcard::to_stdvec(message).map_err(invalid)
}

/// Reads the body of a message.
pub fn decode<T: DeserializeOwned>(body: &[u8]) -> io::Result<T> {
    postcard::from_bytes(body).map_err(invalid)
}

pub fn write(writer: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let body = encode(message)?;
    let length = u32::try_from(body.len()).ok().filter(|&length| length <= LONGEST_FRAME);
    let length = length.ok_or_else(|| invalid("the message is too long"))?;
    writer.write_all(&length.to_le_bytes())?;
    writer.write_all(&body)?;
    writer.flush()
}

/// Reads one message. Returns `None` if the connection closes between two messages.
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
    decode(&body).map(Some)
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}
