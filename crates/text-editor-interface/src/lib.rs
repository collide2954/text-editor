//! The messages between the editor and the code of a plugin.
//!
//! A plugin is a WebAssembly component for `wasm32-wasip2`. The editor connects it to a stream of
//! frames, one for each message. The plugin sends its views as data, and the editor draws them, so
//! the editor contains no code for a single plugin.
//!
//! The messages have the version of the plugin interface. A new variant or a new enum goes to the end,
//! and an editor never sends one to a plugin for an older version.

pub mod address;
#[cfg(feature = "tokio")]
mod calls;
pub mod chat;
#[cfg(feature = "clock")]
pub mod clock;
mod document;
#[cfg(feature = "tokio")]
mod exchange;
#[cfg(feature = "tokio")]
mod folder;
mod frame;
#[cfg(all(target_os = "wasi", feature = "tokio"))]
mod guest;
mod guide;
#[cfg(feature = "http")]
pub mod http;
pub mod keys;
mod mirror;
pub mod path;
pub mod picture;
#[cfg(feature = "tokio")]
mod questions;
mod secret;
mod service;
pub mod skeleton;
pub mod text;
mod view;

use serde::{Deserialize, Serialize};

#[cfg(feature = "tokio")]
pub use calls::{
    Calls, Connection, LARGEST_OUTPUT, NewFile, ProgramOutput, RunningProgram, SelectedFile,
};
pub use document::{
    Block, BlockId, BlockMirror, Button, ButtonIcon, ButtonMirror, Document, DocumentEvent,
    DocumentId, DocumentPlace, TextEdit, edited,
};
#[cfg(feature = "tokio")]
pub use exchange::exchange;
#[cfg(feature = "tokio")]
pub use folder::Folder;
#[cfg(feature = "tokio")]
pub use frame::stream::{LONGEST_FRAME, receive, send};
pub use frame::{decode, encode};
#[cfg(all(target_os = "wasi", feature = "tokio"))]
pub use guest::{connect, run};
pub use guide::{Binding, Guide, Pending};
pub use mirror::Mirror;
#[cfg(feature = "tokio")]
pub use questions::Questions;
pub use secret::Secret;
pub use service::{
    Call, ConnectionId, FileId, FolderId, LARGEST_FILE, LARGEST_PART, MOST_CONNECTIONS,
    MOST_FOLDER_FILES, MOST_WAITING, Opened, OpenedFolder, Outcome, PlannedFile, Problem, Program,
    Project, RATE, RequestId, Security, ServiceEvent, StoredFile, Stream,
};
pub use view::{Input, Line, Piece, Place, Strip, Tone, View, ViewId, cell, difference};
#[cfg(target_os = "wasi")]
#[doc(hidden)]
pub use wasip2;

/// The ID of a question, which the plugin chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct QuestionId(pub u32);

/// The ID of a picture, which the plugin chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PictureId(pub u64);

/// A message from the editor to a plugin. A later version of the interface can add messages, so a plugin
/// ignores those that it does not know.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ToPlugin {
    /// A window uses the plugin now. The plugin sends its views again, because this can be another
    /// window than before.
    Attached {
        /// The name of the time zone of the user, such as `Europe/Berlin`.
        zone: String,
        /// The width of the window in cells.
        width: u16,
    },
    /// The window has closed. Only a plugin with a lasting connection gets this and continues.
    Detached,
    /// The user runs a command from the manifest of the plugin.
    Run {
        command: String,
        place: Option<Place>,
    },
    /// The user has answered a question. Without an answer, the user has canceled it.
    Answered {
        question: QuestionId,
        answer: Option<Answer>,
    },
    /// The lines of a view that the window shows, from `first` to `end`, without `end`. The range is
    /// empty as soon as the window shows something else.
    Shown {
        view: ViewId,
        first: u32,
        end: u32,
        /// Whether the window has the keyboard focus and the cursor is in this view.
        is_read: bool,
        /// The number of [`FromPlugin::Change`] messages since the last [`FromPlugin::Open`] of the
        /// view. With a smaller number than its own, the plugin has newer lines, and another range
        /// follows for them.
        changes: u32,
    },
    Resized {
        width: u16,
    },
    /// A view has closed.
    Closed {
        view: ViewId,
    },
    /// The response to a [`Call`].
    Replied {
        request: RequestId,
        result: Result<Outcome, Problem>,
    },
    Service(ServiceEvent),
    /// The user runs a command that needs a project, outside the views of the plugin.
    RunIn {
        command: String,
        project: Project,
    },
    /// The text in the prompt of a [`Form::Search`] has changed.
    Typed {
        question: QuestionId,
        text: String,
    },
    /// The incomplete key sequence of the user, or `None` as soon as it ends. Only a plugin with a
    /// command for the view `guide` gets this. It never contains text of the user, a key in a prompt
    /// or a key in the terminal.
    Pending(Option<Pending>),
    /// Only a plugin with file extensions in the `[code]` of its manifest gets this.
    Document(DocumentEvent),
    /// The user runs a command from the manifest of the plugin in a document.
    RunAt {
        command: String,
        place: DocumentPlace,
        /// The project of the document, if the manifest has `project = true` for the command.
        project: Option<Project>,
    },
}

/// A message from a plugin to the editor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromPlugin {
    /// Adds a view, or replaces the one with the same ID. The text of the user in an open input stays.
    Open(View),
    /// Replaces the lines from `first` to `end`, without `end`. The cursor stays at its item. In a
    /// view with an input, the visible lines stay too.
    Change {
        view: ViewId,
        first: u32,
        end: u32,
        lines: Vec<Line>,
    },
    /// Replaces the text for the mode line. `is_unfinished` is whether the view has something that
    /// would be lost if the user closed it.
    Status {
        view: ViewId,
        status: String,
        is_unfinished: bool,
    },
    /// Replaces the text `old` at the start of an input. If the user has changed that text, nothing
    /// happens. A line break at the end of `new` counts only if there is text after it. `cursor` is
    /// the position of the cursor in `new`, in bytes. Without it, the cursor stays at its text.
    Edit {
        view: ViewId,
        old: String,
        new: String,
        cursor: Option<u32>,
    },
    /// Shows a view in the window.
    Show {
        view: ViewId,
    },
    /// Moves the cursor to a cell of a line. In a view with an input, this line becomes the first
    /// visible one. If all lines after it are visible anyway, the cursor goes to the input instead.
    Go {
        view: ViewId,
        line: u32,
        cell: u16,
    },
    /// Closes a view, unless the user has written something in its input.
    Close {
        view: ViewId,
    },
    /// Shows a line of text below the view.
    Say(String),
    /// Asks the user. A question with the same ID is replaced. The question waits while the user does
    /// something outside the plugin.
    Ask {
        question: QuestionId,
        label: String,
        form: Form,
    },
    /// Removes a question that the user does not have to answer any more.
    Withdraw {
        question: QuestionId,
    },
    /// The number of new things for the mode line. The editor shows it next to the name of the plugin
    /// while it is not 0.
    Count(u32),
    /// Opens a web page in the browser of the user. This needs the right to use the network.
    Browse(String),
    /// Adds a picture for the lines with this ID. The pixels have the order red, green, blue, alpha.
    Picture {
        picture: PictureId,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    },
    Forget {
        picture: PictureId,
    },
    /// The reason to ask before the window closes, such as a message that is not sent yet.
    Unfinished(Option<String>),
    Call {
        request: RequestId,
        call: Call,
    },
    /// The choices for a [`ToPlugin::Typed`] with this text. They are ignored if the text has changed
    /// since then. `problem` is the reason why there are none, or an empty string.
    Found {
        question: QuestionId,
        text: String,
        choices: Vec<Choice>,
        problem: String,
    },
    /// Moves the cursor to a cell of a line. If the line is visible, no line moves.
    Point {
        view: ViewId,
        line: u32,
        cell: u16,
    },
    /// Shows the keys that can follow, or replaces the list that is visible.
    Guide(Guide),
    /// Replaces the blocks of a document. `changes` is the number of [`DocumentEvent::Changed`]
    /// messages since the last [`DocumentEvent::Opened`] of the document. The editor moves the blocks
    /// with the later changes.
    Blocks {
        document: DocumentId,
        changes: u32,
        blocks: Vec<Block>,
    },
    /// Scrolls to the end of a block, now and after each change of the block, until the next key of
    /// the user. The line with the cursor stays visible. This works only after a command or an answer.
    Reveal {
        document: DocumentId,
        block: BlockId,
    },
    /// Replaces the texts in the mode line of a document. `state` follows the language, such as `run`
    /// in `(Python:run)`, and `note` stands alone, such as `2 outdated`. While there is a `state`, the
    /// editor asks before it closes the document or quits.
    DocumentStatus {
        document: DocumentId,
        state: String,
        note: String,
    },
    /// Shows a document with the cursor at a position. `changes` is the same number as for the blocks.
    /// The user can return to the last position with `go-back`. This works only after a command or an
    /// answer.
    GoIn {
        document: DocumentId,
        changes: u32,
        position: u32,
    },
    /// Adds a view for the pane below the file, or replaces the one with the same ID. Such a view does
    /// not have an input. [`FromPlugin::Show`] opens the pane and moves the cursor into it.
    OpenBelow(View),
    /// Opens the pane with a view from [`FromPlugin::OpenBelow`], but the cursor stays in the file.
    /// Nothing happens while the user works in another pane, such as the terminal.
    Peek {
        view: ViewId,
    },
    /// Replaces the pictures of a view that are beside those in its lines, each with the number of its
    /// line. The next [`FromPlugin::Change`] of the view removes them.
    Strips {
        view: ViewId,
        strips: Vec<(u32, Strip)>,
    },
    /// Opens a page in the browser of the user, with at most [`LARGEST_PAGE`] bytes. The editor stores
    /// it in a file, which goes away with the window, so the page cannot refer to other files. This
    /// needs the right `browser`, and works only after a command or an answer.
    OpenPage {
        format: PageFormat,
        content: Vec<u8>,
    },
    /// Replaces the buttons that the plugin has added to a document. `changes` is the same number as for
    /// the blocks.
    Buttons {
        document: DocumentId,
        changes: u32,
        buttons: Vec<Button>,
    },
    /// Replaces the text from `start` to `end`, without `end`, in one undo step. `changes` is the same
    /// number as for the blocks. If the text has changed since then, nothing happens. This needs
    /// `edits = true` in the manifest, and works only after a command or an answer.
    Replace {
        document: DocumentId,
        changes: u32,
        start: u32,
        end: u32,
        text: String,
    },
}

/// The maximum size of a page for the browser in bytes.
pub const LARGEST_PAGE: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageFormat {
    Html,
    Pdf,
}

/// The kind of answer that a question needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Form {
    Text {
        initial: String,
    },
    /// A password or a code. The editor shows asterisks, and the text never goes into the history or
    /// the clipboard.
    Hidden,
    /// `y` or `n`.
    Confirmation,
    /// The path of a file. The plugin gets access to this file and to no other.
    File,
    /// One of these choices. The user types a part of its name to find it. The answer is
    /// [`Answer::Text`] with the name.
    Choice {
        choices: Vec<Choice>,
    },
    /// One of the choices that the plugin sends each time the user types.
    Search,
    /// A text like that of [`Form::Text`]. The keys for up and down replace it with one of the earlier
    /// texts, which are in ascending order of their time.
    Recall {
        earlier: Vec<String>,
    },
    /// The path of a folder. The plugin can read the files in it from then on, also in later sessions,
    /// until the user removes the plugin. The editor adds this to the label. The answer is
    /// [`Answer::Folder`], and [`Call::ReadPart`], [`Call::ReadFile`] and [`Call::ListFolder`] read
    /// the folder.
    Folder,
}

/// A row of a list in a prompt. The names of a list differ.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub name: String,
    /// The text in the second column, such as a version.
    pub detail: String,
    /// The text in the third column.
    pub help: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Answer {
    Text(String),
    Hidden(String),
    Confirmed(bool),
    File(Opened),
    /// The full path of a folder, which the plugin can store for the next session.
    Folder(String),
}

impl std::fmt::Debug for Answer {
    /// Leaves out a hidden text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(text) => f.debug_tuple("Text").field(text).finish(),
            Self::Hidden(_) => f.write_str("Hidden"),
            Self::Confirmed(is_yes) => f.debug_tuple("Confirmed").field(is_yes).finish(),
            Self::File(file) => f.debug_tuple("File").field(file).finish(),
            Self::Folder(path) => f.debug_tuple("Folder").field(path).finish(),
        }
    }
}
