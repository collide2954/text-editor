mod actions;
mod choices;
mod completion;
mod conflicts;
mod definition;
mod description;
mod dired;
mod disk;
mod documents;
mod environments;
mod files;
mod found;
mod git;
mod git_view;
mod growth;
mod guide;
mod host;
mod journal;
mod last_session;
mod letters;
mod links;
mod macros;
mod marks;
mod modal;
mod names;
mod options;
mod outcomes;
mod output;
mod pane_view;
mod panes;
mod places;
mod plugin_code;
mod plugin_list;
mod plugin_view;
mod plugins;
mod preview;
mod project_files;
mod project_search;
mod prompts;
mod questions;
mod quit;
mod reading;
mod references;
mod rename;
mod replace;
mod save;
mod save_as;
mod search;
mod signature;
mod symbols;
mod testing;
mod themes;
mod trust;
mod work;

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ops::Range;
use std::time::Instant;

use text_editor_interface::text::plain_name;
use text_editor_interface::{PageFormat, RequestId};
use text_editor_plugin::PositionFormat;
use text_editor_protocol::{
    ActionId, Answer, Call, Event, FileId, LONGEST_FILE, PluginVersion, Problem, Reply, Request,
    ServerId, ServerState, Service, Signature, Step, TerminalId,
};
use text_editor_text::{
    Change, Document, Motion, Place, Selection, Selections, Side, Text, joined,
};

use crate::command::{
    Command, DEFAULT_KEYS, INPUT_KEYS, LISTING_KEYS, NAME_KEYS, PLUGIN_LIST_KEYS, RESULT_KEYS,
    TERMINAL_KEYS, VIEW_KEYS,
};
use crate::completion::{List, Places};
use crate::documentation::DocumentationPane;
use crate::file::{File, Kept};
use crate::journal::JournalJob;
use crate::key::{Key, Name};
use crate::link::Link;
use crate::mode::{ModeLine, ServerMark};
use crate::moves::{Still, Tracker};
use crate::panes::{Extent, Layout, Panes, Slot};
use crate::plugins::PluginJob;
use crate::question::{Question, list};
use crate::results;
use crate::screen::{Pane, Row, Screen, cut, length};
use crate::terminal::{Terminal, TerminalPane, height, pasted};
use completion::Asked;
pub use definition::Here;
use definition::Revisions;
use dired::Reading;
use documents::Cursor;
use found::Unchanged;
use git_view::{GitCall, GitView};
use growth::{Growing, Growth};
use guide::Guides;
use journal::Journaling;
use macros::Macros;
pub use modal::KeyTable;
use modal::{KeyTables, Modes, Putting, Registers, Repeat, Typing};
use plugin_code::PluginCode;
use plugin_list::PluginList;
use project_search::Before;
pub use prompts::Prompt;
use prompts::Purpose;
use questions::Blocked;
use reading::{Cover, Covers, Focused};
use rename::{Rewrite, Rewriting};
use save::{LateSave, Together};
use search::{LastSearch, SWITCH};
use signature::Argument;
use themes::{ModeLines, Themes};
use work::{Past, Task};

/// The ID of the requests that never get a reply.
const UNANSWERED: u64 = 0;

/// A side effect that the window performs for the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Send(Request),
    Copy(String),
    Paste,
    /// Sets the primary selection, which a middle click pastes in any program.
    OfferSelection(String),
    Quit,
    /// Calls [`Editor::give_up`] with this call ID after a timeout.
    Limit(u64),
    /// Sends a job to the plugin threads.
    Plugins(PluginJob),
    /// Opens a page in the browser, by its URL or its path on this computer.
    Browse(String),
    /// Stores the page of a plugin until the window closes, and opens it in the browser.
    OpenPage(PageFormat, Vec<u8>),
    /// Stores the name of the last `M-x` command, so that the next session lists it first.
    Remember(String),
    /// Sends a job to the thread of the journal.
    Journal(JournalJob),
    /// Replaces the connection with one to a new host. The effects after this one are for the new host.
    StartHost,
}

/// Whether [`Editor::look`] is due when the keyboard focus returns from the terminal to a file. A
/// command in the terminal may have changed files or the state of Git.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Look {
    #[default]
    Done,
    Due,
}

/// The action after the host has opened a file.
#[derive(Clone, Debug)]
enum Opening {
    Show,
    Definition {
        here: Here,
        position: usize,
    },
    Link(Place),
    /// Moves to the first merge conflict in the file.
    Conflict,
    /// The file belongs to a change of several files.
    Rewrite {
        path: String,
        change: Change,
        rewrite: Rewrite,
    },
    /// The file opens for the call of a plugin.
    Followed {
        plugin: String,
        request: RequestId,
    },
    /// The opened path is the new path of `file`, which was moved or renamed.
    Moved {
        file: FileId,
    },
    /// A new host opens the file that an earlier one had open under this ID.
    Again {
        file: FileId,
    },
    /// A file of the last session with its index, or `None` for the call after all of them.
    Restored {
        file: Option<usize>,
    },
    /// The file gets the changes that the user has made in the results of a search.
    Found {
        path: String,
    },
    /// The file of a line in these results.
    Match {
        position: usize,
    },
    /// The user no longer wants the file.
    Canceled,
}

impl Opening {
    /// Whether the file opens as a part of other work, which must also hear about a failure.
    const fn is_part(&self) -> bool {
        matches!(self, Self::Rewrite { .. } | Self::Followed { .. } | Self::Found { .. })
    }
}

/// A pending request about the text at the cursor. Its response is dropped if the cursor has moved.
#[derive(Clone, Debug)]
enum Lookup {
    /// The type of a name, for the minibuffer.
    Title(Here),
    Documentation(Here),
    /// The highlights of this code in a document.
    Colors {
        cover: Cover,
        code: Vec<String>,
    },
    /// The signature of the call around an argument.
    Signature(Argument),
    Definition {
        here: Here,
        revisions: Revisions,
    },
    References {
        here: Here,
        revisions: Revisions,
    },
    /// The symbols of the current file.
    Symbols {
        here: Here,
        revisions: Revisions,
    },
    /// The symbols of the project for the input of a prompt.
    ProjectSymbols {
        query: String,
        revisions: Revisions,
    },
    Actions {
        here: Here,
        only_fixes: bool,
    },
    /// The changes of a code action in the list.
    Outcome {
        action: ActionId,
        revisions: Revisions,
    },
    SyntaxNodes(Here),
}

#[derive(Clone, Debug)]
enum Waiting {
    Lookup(Lookup),
    Open(Opening),
    Entries {
        revision: u64,
    },
    Import {
        file: FileId,
        revision: u64,
        /// The undo step that inserted the completion.
        step: usize,
    },
    Changes {
        rewrite: Rewrite,
        revisions: Revisions,
    },
    Folder(Reading),
    Standings {
        listing: String,
    },
    Preview {
        path: String,
    },
    Plan(Task),
    Work {
        task: Task,
        steps: Vec<Step>,
    },
    TakeBack {
        work: u64,
    },
    Save {
        file: FileId,
        /// The undo step that contains the saved text.
        step: usize,
    },
    /// `file` is `None` for `*scratch*`. `path` is the one that the host received.
    SaveAs {
        file: Option<FileId>,
        path: String,
        revision: u64,
        /// The undo step that contains the saved text.
        step: usize,
    },
    /// The current folder of the host, for a prompt in `*scratch*`.
    CurrentFolder,
    /// The names in a folder, for the completion of a path.
    Names {
        folder: String,
    },
    /// The files of the project around a folder, for the prompt that finds one.
    ProjectFiles {
        folder: String,
        all: bool,
    },
    /// The results of a search in the project.
    Results {
        search: results::Search,
    },
    /// The content of a file on the disk.
    Reload {
        file: FileId,
        revision: u64,
        /// The user has confirmed that the content replaces unsaved changes.
        reverts: bool,
    },
    Format {
        file: FileId,
        revision: u64,
        text: Text,
        /// The undo step that corrected the imports.
        step: Option<usize>,
    },
    Stage {
        file: FileId,
        name: String,
    },
    Commit {
        file: FileId,
        message: String,
    },
    /// The environments for the prompt of `select-environment`.
    Environments {
        file: FileId,
    },
    /// The environments after a selection.
    Environment {
        file: FileId,
        folder: Option<String>,
    },
    /// A call of the Git view.
    Git(GitCall),
    Terminal,
    Program,
    /// The program in the terminal, before the editor quits.
    LastProgram,
    /// The text of the terminal.
    Output,
    Test {
        file: FileId,
        command: Command,
    },
    /// The code at the cursor, for the terminal.
    Code,
    /// The line and the column of a link in the terminal.
    Link(Place),
    /// The response lists the plugin packages that are missing on the host.
    Plugins,
    /// The start of the code of a plugin. `command` is the one that started it.
    StartPlugin {
        plugin: String,
        command: Option<String>,
    },
    /// The project for a command of a plugin.
    ProjectFor {
        plugin: String,
        command: String,
        /// The cursor for a command in a file that the plugin follows.
        cursor: Option<Cursor>,
    },
    Trust {
        has_subfolders: bool,
        /// The user has typed the folder, and did not answer a question about it.
        is_typed: bool,
    },
    /// The response is ignored, unless it is an error.
    Nothing,
    /// The call has timed out, and any response is ignored.
    GivenUp,
}

/// A run of `cut-to-end-of-line` commands, which any other command ends.
#[derive(Debug, Default)]
struct Kills {
    /// The text of all commands for each cursor, which the clipboard holds together.
    pieces: Vec<String>,
    /// Whether the current key continued the run.
    has_continued: bool,
}

#[derive(Debug)]
pub struct Editor {
    /// The open files. Never empty.
    files: Vec<File>,
    current: usize,
    /// Counter that increases each time a file is shown.
    turn: u64,
    marking: bool,
    prompt: Option<Prompt>,
    message: String,
    keys: HashMap<Vec<Key>, Command>,
    /// The key bindings in a listing, which take precedence over `keys`.
    listing_keys: HashMap<Vec<Key>, Command>,
    /// The key bindings in a listing with editable names, which take precedence over `keys`.
    name_keys: HashMap<Vec<Key>, Command>,
    /// The key bindings in the results of a search in the project, which take precedence over `keys`.
    result_keys: HashMap<Vec<Key>, Command>,
    /// The key bindings in the terminal and in its output, which take precedence over `keys`.
    terminal_keys: HashMap<Vec<Key>, Command>,
    /// The key bindings in a view of a plugin without an input, which take precedence over `keys`.
    view_keys: HashMap<Vec<Key>, Command>,
    /// The key bindings in the list of the plugins, which take precedence over `keys`.
    plugin_list_keys: HashMap<Vec<Key>, Command>,
    /// The key bindings in a view of a plugin with an input, which take precedence over `keys`.
    input_keys: HashMap<Vec<Key>, Command>,
    pending: Vec<Key>,
    /// The start of a key sequence that will leave the open prompt.
    chord: Vec<Key>,
    waiting: HashMap<u64, Waiting>,
    next_call: u64,
    formats: bool,
    together: Together,
    late_save: Option<LateSave>,
    unchanged: Unchanged,
    /// The IDs of the save calls that must finish before the editor quits.
    last_saves: Vec<u64>,
    kills: Kills,
    /// The text of each cursor in the last copy with several cursors. The same number of cursors gets
    /// it back piece by piece.
    pieces: Vec<String>,
    rewriting: Rewriting,
    /// The position before each jump, with the latest at the end.
    back: Vec<(FileId, usize)>,
    /// The positions that `go-back` has left.
    forward: Vec<(FileId, usize)>,
    questions: VecDeque<Prompt>,
    /// The names of the commands that were run with `M-x`, with the latest first.
    recent: Vec<String>,
    asking: VecDeque<Question>,
    /// The last question that the minibuffer showed.
    seen: Option<Question>,
    /// The refused questions, which are not asked again.
    refused: Vec<Question>,
    /// The question that blocks an action, and the action, which runs again after a yes.
    after_yes: Option<(Question, Blocked)>,
    /// The file that is being saved, and the action that needs the saved file.
    after_save: Option<(FileId, Blocked)>,
    /// The active plugins, or `None` before the first [`Editor::set_plugins`].
    plugins: Option<Vec<PluginVersion>>,
    themes: Themes,
    mode_lines: ModeLines,
    key_tables: KeyTables,
    /// The last known states of the language servers.
    servers: HashMap<ServerId, ServerState>,
    /// The IDs of the plugins that are being downloaded.
    downloading: Vec<String>,
    /// Path of the file or the folder that was opened during a prompt. It is shown after the prompt
    /// closes.
    late: Option<String>,
    last_search: Option<LastSearch>,
    /// The window before the search in the project whose prompt is open.
    before: Before,
    list: Option<List>,
    asked: Option<Asked>,
    places: Option<Places>,
    title: Option<(Here, String)>,
    /// The signature of a call, or `None` if the server does not have one for this argument.
    signature: Option<(Argument, Option<Signature>)>,
    /// The argument of the pending request for a signature.
    asked_signature: Option<Argument>,
    growth: Option<Growth>,
    growing: Option<Growing>,
    /// The position of the cursor after the last key, if that key changed the text.
    edited: Option<Here>,
    /// The panes of the window. Those with a file show the one that is in them.
    panes: Panes,
    terminal: Option<Terminal>,
    covers: Covers,
    cover: Option<Cover>,
    /// The link in the output of the terminal where the mouse button is pressed.
    pressed: Option<Link>,
    /// The completed file operations, with the latest at the end.
    past: Vec<Past>,
    /// The end of the last action that can delete files.
    last_work: Option<Instant>,
    /// Whether the terminal or the document in its pane has the keyboard focus.
    in_pane: bool,
    look: Look,
    /// The reason for the closed connection to the host, or `None` while it is open.
    ended: Option<String>,
    /// The number of hosts that have ended.
    hosts: u32,
    /// The files that the new host has not opened yet, by the ID from the old one.
    lost: BTreeSet<FileId>,
    /// The closed pane, kept for its closing animation until the next key.
    leaving: Option<Pane>,
    tracker: Tracker,
    code: PluginCode,
    guides: Guides,
    plugin_list: PluginList,
    git_view: Box<GitView>,
    /// The formats of positions in the errors of the languages with an active plugin.
    positions: Vec<PositionFormat>,
    modes: Modes,
    registers: Registers,
    /// The place of the text that the clipboard has to send first.
    putting: Option<Putting>,
    /// The number of the texts from the clipboard that nothing waits for any more.
    late_texts: usize,
    repeat: Repeat,
    /// The text that is typed since the last movement, in a mode that inserts text.
    typing: Option<Typing>,
    /// The keys that wait for the text of the clipboard.
    queue: VecDeque<Key>,
    macros: Macros,
    journaling: Box<Journaling>,
    /// The rows and cells of the window that the file and the terminal share.
    size: (usize, usize),
}

/// Reads a table of keys.
fn bindings(list: &[(&str, Command)]) -> HashMap<Vec<Key>, Command> {
    let list = list.iter().filter_map(|(keys, command)| {
        let keys = keys.split(' ').map(str::parse).collect::<Result<_, _>>().ok()?;
        Some((keys, *command))
    });
    list.collect()
}

impl Default for Editor {
    fn default() -> Self {
        let mut scratch = File::default();
        scratch.enter(0);
        Self {
            files: vec![scratch],
            current: 0,
            turn: 0,
            marking: false,
            prompt: None,
            message: String::new(),
            keys: bindings(DEFAULT_KEYS),
            listing_keys: bindings(LISTING_KEYS),
            name_keys: bindings(NAME_KEYS),
            result_keys: bindings(RESULT_KEYS),
            terminal_keys: bindings(TERMINAL_KEYS),
            view_keys: bindings(VIEW_KEYS),
            plugin_list_keys: bindings(&[VIEW_KEYS, PLUGIN_LIST_KEYS].concat()),
            input_keys: bindings(INPUT_KEYS),
            pending: Vec::new(),
            chord: Vec::new(),
            waiting: HashMap::new(),
            next_call: 1,
            formats: true,
            together: Together::default(),
            late_save: None,
            unchanged: Unchanged::default(),
            last_saves: Vec::new(),
            kills: Kills::default(),
            pieces: Vec::new(),
            rewriting: Rewriting::default(),
            back: Vec::new(),
            forward: Vec::new(),
            questions: VecDeque::new(),
            recent: Vec::new(),
            asking: VecDeque::new(),
            seen: None,
            refused: Vec::new(),
            after_yes: None,
            after_save: None,
            plugins: None,
            themes: Themes::default(),
            mode_lines: ModeLines::default(),
            key_tables: KeyTables::default(),
            servers: HashMap::new(),
            downloading: Vec::new(),
            late: None,
            last_search: None,
            before: Before::default(),
            list: None,
            asked: None,
            places: None,
            title: None,
            signature: None,
            asked_signature: None,
            growth: None,
            growing: None,
            edited: None,
            panes: Panes::default(),
            terminal: None,
            covers: Covers::default(),
            cover: None,
            pressed: None,
            past: Vec::new(),
            last_work: None,
            in_pane: false,
            look: Look::Done,
            ended: None,
            hosts: 0,
            lost: BTreeSet::new(),
            leaving: None,
            tracker: Tracker::default(),
            code: PluginCode::default(),
            guides: Guides::default(),
            plugin_list: PluginList::default(),
            git_view: Box::default(),
            positions: Vec::new(),
            modes: Modes::default(),
            registers: Registers::default(),
            putting: None,
            late_texts: 0,
            repeat: Repeat::default(),
            typing: None,
            queue: VecDeque::new(),
            macros: Macros::default(),
            journaling: Box::default(),
            size: (24, 80),
        }
    }
}

impl Editor {
    fn file(&self) -> &File {
        &self.files[self.current]
    }

    fn file_mut(&mut self) -> &mut File {
        &mut self.files[self.current]
    }

    pub fn document(&self) -> &Document {
        &self.file().document
    }

    pub const fn prompt(&self) -> Option<&Prompt> {
        self.prompt.as_ref()
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Shows a message about something outside the editor.
    pub fn report(&mut self, message: String) {
        self.message = message;
    }

    pub fn is_modified(&self) -> bool {
        self.file().is_modified()
    }

    /// Returns the file name of the current file.
    pub fn name(&self) -> &str {
        self.file().name()
    }

    /// Returns the keys of an incomplete key sequence, such as `C-x`.
    pub fn pending(&self) -> String {
        shown(&[self.operator_keys().unwrap_or_default(), &self.pending].concat())
    }

    /// Turns the animations on or off.
    pub const fn set_motion(&mut self, is_on: bool) {
        self.tracker.is_on = is_on;
    }

    /// Ends all running animations.
    fn stop_motion(&mut self) {
        self.tracker.stop();
        self.leaving = None;
    }

    /// Sets the size of the window, and resizes the terminal.
    pub fn set_size(&mut self, rows: usize, cells: usize) -> Vec<Effect> {
        if self.in_pane && self.size.1 != cells {
            // The lines of the pane are wrapped again, so the saved positions are not valid.
            self.end_search();
            self.show_waiting();
        }
        if self.size != (rows, cells) {
            self.close_letters();
        }
        let has_new_width = self.size.1 != cells;
        self.size = (rows, cells);
        self.tell_sizes(has_new_width)
    }

    /// Returns the content of the window for a text area with this many rows and cells.
    pub fn screen(&mut self, rows: usize, cells: usize) -> Screen {
        self.settle_panes();
        let is_active = self.in_pane;
        let most = guide::most_lines(rows);
        let question = self.shown_question(most);
        let is_asked = question.is_some();
        // A long question or message has its first lines in the place of the list of keys.
        let (above, line) = question.or_else(|| self.long_line(most)).unzip();
        let guide = above.unwrap_or_else(|| self.guide_rows(rows).to_vec());
        let shown = rows.saturating_sub(guide.len()).max(1);
        let extent = Extent { rows, shown, cells: self.size.1 };
        let (layout, documentation, terminal) = self.tool_pane(extent);
        let has_icons = self.theme().is_some_and(|theme| theme.file.icons);
        self.fit_file(&layout, cells, has_icons);
        // The visible lines of the file are known only now.
        self.renew_labels_in(false);
        let list = self.list_pane();
        let is_asking = self.prompt.as_ref().is_some_and(Prompt::is_question);
        let has_question = is_asked || is_asking;
        let hint = self.hint();
        let moves = self.tracker.compare(Still {
            file: self.file().id(),
            pane: self.panes.current,
            has_pane: layout.has_tool_below(),
            has_lists: [list.is_some(), hint.is_some()],
            has_question,
        });
        // While the pane below all others slides, the panes above it have room for more rows.
        let extra = moves.pane.map_or(0, |_| extent.rows);
        let others = self.other_file_panes(&layout, (cells, extra), has_icons);
        let wants_key = match &self.prompt {
            Some(prompt) => prompt.is_question() || !self.types() || self.has_labels(),
            None => !self.pending.is_empty() || self.in_documentation() || !self.types(),
        };
        let note = self.guides.note().map(str::to_owned);
        let note = note.unwrap_or_else(|| self.search_note());
        let rows = |shown| self.marked_rows(shown);
        let file = self.file();
        let shown = file.view.shown();
        let around = moves.text.map_or(0, |_| extent.rows);
        let (bottom_label, bottom_cursor) = self.ends_of_prompt(line.as_deref()).unzip();
        let (bottom, bottom_strong) = self.bottom_line(line);
        let (servers, counts) = (self.server_marks(file), self.code.counts());
        let (mode, cursor) = self.shown_mode();
        let mode = ModeLine {
            servers,
            counts,
            editing: mode.filter(|_| !is_active),
            ..file.mode(!is_active)
        };
        Screen {
            pane: self.panes.current,
            others,
            layout,
            top: shown.start,
            above: rows(shown.start.saturating_sub(around)..shown.start),
            below: rows(shown.end..shown.end + around),
            rows: rows(shown),
            is_listing: file.is_listing(),
            more_digits: file.more_digits(),
            mode,
            bottom_cursor,
            bottom,
            bottom_label: bottom_label.unwrap_or(0),
            bottom_strong,
            has_question,
            note,
            guide,
            hint,
            leaving: self.leaving.clone(),
            terminal,
            documentation,
            list,
            cursor,
            wants_key,
            moves,
        }
    }

    /// Returns rows of the visible file with the matches, the labels and the buttons in them.
    fn marked_rows(&self, shown: Range<usize>) -> Vec<Row> {
        let mut rows = self.file().rows(shown, &self.code.pictures);
        self.mark_matches(&mut rows);
        self.mark_replaced(&mut rows);
        self.label_rows(&mut rows);
        self.show_conflicts(self.file(), &mut rows);
        self.add_buttons(self.file(), &mut rows);
        rows
    }

    /// Returns rows of a file in a pane without the last keyboard focus.
    fn plain_rows(&self, file: &File, shown: Range<usize>) -> Vec<Row> {
        let mut rows = file.rows(shown, &self.code.pictures);
        self.show_conflicts(file, &mut rows);
        self.add_buttons(file, &mut rows);
        rows
    }

    /// Returns the areas of the panes, with the read-only document or the terminal.
    fn tool_pane(
        &mut self,
        extent: Extent,
    ) -> (Layout, Option<DocumentationPane>, Option<TerminalPane>) {
        let has_list = self.has_completions_pane();
        let panes = if has_list { self.panes_with_tool() } else { self.panes.clone() };
        let focus = if has_list { Slot::Tool } else { self.focus() };
        let most = panes.layout(extent, height(extent.rows), focus).find(Slot::Tool);
        let completions = most.and_then(|most| self.completions_pane(most));
        let mut content = completions.as_ref().map(|pane| pane.height);
        if let Some(most) = most.filter(|_| completions.is_none())
            && let Some(covering) = self.covering_mut()
        {
            if panes.fits_tool() {
                covering.fit(most.cells, most.rows);
            } else {
                covering.fill(most.cells, most.rows);
            }
            content = Some(covering.rows());
        }
        let layout = panes.layout(extent, content.unwrap_or(extent.rows), focus);
        let own = layout.find(Slot::Tool);
        if let Some(own) = own.filter(|_| completions.is_none())
            && let Some(covering) = self.covering_mut()
        {
            covering.cover(own.rows - own.shown);
        }
        self.refresh_search();
        self.refresh_replacement();
        self.renew_labels_in(true);
        let Some(own) = own else { return (layout, None, None) };
        let documentation = completions.or_else(|| {
            let mut pane = self.cover_pane(self.in_pane)?;
            self.mark_matches_in_pane(&mut pane.rows);
            self.label_rows_in_pane(&mut pane.rows);
            Some(pane)
        });
        let editing = self.shown_mode().0.filter(|_| self.in_pane);
        let documentation = documentation
            .map(|pane| DocumentationPane { mode: ModeLine { editing, ..pane.mode }, ..pane });
        let documentation = documentation.map(|pane| match self.cover {
            Some(Cover::Output) if self.terminal.is_some() => {
                DocumentationPane { key_help: "q returns to the shell", ..pane }
            }
            _ => pane,
        });
        let terminal = self.terminal_pane(own.rows).filter(|_| documentation.is_none());
        let terminal = terminal.map(|pane| pane.cover(own.rows - own.shown));
        (layout, documentation, terminal)
    }

    /// Returns the length of the prompt's label in bytes, and the cell of its cursor. `line` is the last
    /// line of a label that is too long for the minibuffer.
    fn ends_of_prompt(&self, line: Option<&str>) -> Option<(usize, usize)> {
        let prompt = self.prompt.as_ref()?;
        let label = line.map_or_else(|| plain_name(&prompt.label), str::to_owned);
        Some((label.len(), length(&label) + length(&spaced(&prompt.visible(prompt.before())))))
    }

    /// Whether the keys wait for a file that is opening.
    fn is_delayed(&self) -> bool {
        !self.queue.is_empty() && self.is_opening()
    }

    /// Returns the text of the minibuffer, with the range of its strong part. `line` is a question, or
    /// the last line of a message that is too long for the minibuffer.
    fn bottom_line(&self, line: Option<String>) -> (String, Range<usize>) {
        match (&self.prompt, line) {
            (_, Some(line)) if !self.is_delayed() => (line, 0..0),
            (Some(prompt), _) => {
                let input = spaced(&prompt.visible(&prompt.input));
                (format!("{}{input}", plain_name(&prompt.label)), 0..0)
            }
            _ if self.is_waiting() => (format!("{}-", self.pending()), 0..0),
            _ if self.is_delayed() => ("Opening the file. C-g cancels".into(), 0..0),
            _ if !self.message.is_empty() => (plain_name(&self.message), 0..0),
            (None, _) => match self.macros.text() {
                Some(text) => (text, 0..0),
                None => self.idle_line(),
            },
        }
    }

    pub fn scroll(&mut self, lines: isize) {
        self.tracker.glide();
        self.file_mut().scroll(lines);
    }

    /// Moves the cursor to a row and a cell of the text area. With `extend`, this extends the
    /// selection.
    pub fn click(&mut self, row: usize, cell: usize, extend: bool) -> Vec<Effect> {
        let file = self.file();
        let head = file.position(row, cell);
        let anchor = if extend { file.document.selections().primary().anchor } else { head };
        self.click_at(Selection { anchor, head })
    }

    /// Selects a range of the visible file as a click does, and moves the focus to the file.
    fn click_at(&mut self, selection: Selection) -> Vec<Effect> {
        self.end_search();
        self.stop_motion();
        self.drop_command();
        self.code.note_key();
        self.message.clear();
        self.pressed = None;
        self.kills = Kills::default();
        self.marking = false;
        self.in_pane = false;
        self.close_list();
        let file = self.file_mut();
        file.keep_place();
        file.document.select(&Selections::new(vec![selection]));
        self.end_once();
        self.leave_places();
        self.look_after_panes()
    }

    /// Handles the release of the mouse button, which sets the primary selection. Without a
    /// selection, it opens the link where the button was pressed.
    pub fn release(&mut self) -> Vec<Effect> {
        let pressed = self.pressed.take();
        if !self.has_selection() {
            return pressed.map_or_default(|link| self.follow_link(link));
        }
        vec![Effect::OfferSelection(joined(&self.copied()))]
    }

    /// Pastes at a row and a cell of the text area, or if `place` is `None`, into the pane below
    /// the file. In both cases, an open prompt receives the string instead.
    pub fn paste_at(&mut self, place: Option<(usize, usize)>, text: &str) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.prompt.is_none() {
            match place {
                Some((row, cell)) => effects = self.click(row, cell, false),
                None => self.enter_pane(),
            }
        }
        effects.extend(self.paste_text(&text.replace("\r\n", "\n")));
        effects
    }

    /// Shows the file and the question that waited for a prompt to close. Runs [`Editor::look`] if
    /// the keyboard focus has moved from the terminal to a file for any reason, and updates the
    /// preview to the file at the cursor.
    fn look_after_panes(&mut self) -> Vec<Effect> {
        self.follow_trust();
        self.show_waiting();
        self.tell_refused();
        self.settle_panes();
        let mut effects = self.show_late_status();
        effects.extend(self.show_session());
        effects.extend(self.save_late());
        self.follow_message();
        self.settle_panes();
        self.note_terminal();
        if !self.in_pane && std::mem::take(&mut self.look) == Look::Due {
            effects.extend(self.look());
        }
        effects.extend(self.follow_preview());
        self.settle_mode();
        effects
    }

    const fn note_terminal(&mut self) {
        if self.in_pane && self.cover.is_none() {
            self.look = Look::Due;
        }
    }

    /// Refreshes the listing, and requests a new check of the open files and their repositories.
    /// The window calls this when it receives the focus, because another program may have changed
    /// them.
    pub fn look(&mut self) -> Vec<Effect> {
        let mut effects = self.refresh_visible();
        if self.files.iter().any(|file| file.id().is_some()) {
            effects.push(self.send(Call::Look, Waiting::Nothing));
        }
        effects
    }

    pub fn enter_pane(&mut self) {
        if self.prompt.as_ref().is_some_and(Prompt::has_pane) {
            return;
        }
        self.end_search();
        self.drop_command();
        self.close_list();
        self.in_pane = self.has_pane();
        self.note_terminal();
    }

    fn terminal_pane(&self, height: usize) -> Option<TerminalPane> {
        let Terminal { grid, links, .. } = self.terminal.as_ref()?;
        let (grid, links) = (grid.clone(), links.clone());
        Some(TerminalPane { grid, links, height, is_active: self.in_pane })
    }

    /// Handles a key. While a step waits for the clipboard, the later keys wait too, so that they
    /// keep their order. They also wait for a file that opens or for the results of a search, because they
    /// are for these.
    pub fn press(&mut self, key: Key) -> Vec<Effect> {
        let mut effects = Vec::new();
        if key == CANCEL {
            self.late_texts += usize::from(self.putting.take().is_some());
            self.drop_keys();
            effects = self.cancel_opening();
            self.stop_awaiting_results();
        }
        self.queue.push_back(key);
        effects.extend(self.run_queue());
        effects
    }

    fn run_queue(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        while self.putting.is_none()
            && !self.is_opening()
            && !self.awaits_results()
            && let Some(key) = self.next_key()
        {
            effects.extend(self.press_next(key));
        }
        if self.putting.is_none() {
            self.macros.start_again();
        }
        effects
    }

    fn press_next(&mut self, key: Key) -> Vec<Effect> {
        if !self.is_replacing() {
            self.unchanged = Unchanged::default();
        }
        self.kills.has_continued = false;
        let (was_literal, was_once) = (self.modes.is_literal, self.modes.is_once());
        let mut effects = self.cancel_modes(key);
        effects.extend(self.press_one(key));
        if !self.is_waiting() {
            self.guides.close();
        }
        self.modes.is_literal &= !was_literal || !self.pending.is_empty();
        if was_once && !self.is_in_command() {
            self.end_once();
        }
        self.note_copies(&effects);
        if !self.kills.has_continued {
            self.kills = Kills::default();
        }
        self.leave_places();
        effects.extend(self.look_after_panes());
        effects
    }

    /// Shows the file and the question that waited for a prompt to close. An incomplete key sequence
    /// belongs to the current file and is completed first.
    fn show_waiting(&mut self) {
        if !self.is_in_command() && self.queue.is_empty() {
            self.show_late();
            self.show_late_view();
            self.ask_next();
        }
    }

    fn press_one(&mut self, key: Key) -> Vec<Effect> {
        self.stop_motion();
        self.message.clear();
        self.journaling.forget_names();
        self.last_saves.clear();
        self.pressed = None;
        self.edited = None;
        self.drop_late_lists();
        self.file_mut().follows = true;
        *self.focused().follows = true;
        if self.prompt.is_some() {
            return self.press_in_prompt(key);
        }
        self.pending.append(&mut self.chord);
        self.code.note_key();
        let reads = self.in_documentation() && self.pending.is_empty();
        if reads && key == Key::character('q') {
            self.close_documentation();
            return Vec::new();
        }
        if self.in_pane && !reads && self.pending.is_empty() && !KEPT.contains(&key) {
            let arrows = self.terminal.as_ref().map(|terminal| &terminal.grid);
            let code = key.code(arrows.is_some_and(|grid| grid.has_application_arrows));
            return self.type_in(code);
        }
        self.pending.push(key);
        if let Some(effects) = self.press_in_mode(true) {
            return effects;
        }
        if let Some(own) = self.plugin_keys() {
            if let Some(command) = own.get(&self.pending).cloned() {
                self.pending.clear();
                return self.run_plugin_command(&command);
            }
            if own.keys().any(|keys| keys.starts_with(&self.pending)) {
                return Vec::new();
            }
        }
        if let Some(own) = self.own_keys() {
            if let Some(&command) = own.get(&self.pending) {
                self.pending.clear();
                return self.run(command);
            }
            if own.keys().any(|keys| keys.starts_with(&self.pending)) {
                return Vec::new();
            }
        }
        if let Some(effects) = self.press_in_mode(false) {
            return effects;
        }
        // The list of the keys after an operator has keys of its own.
        if self.operator_keys().is_some()
            && let Some(effects) = self.press_in_guide()
        {
            return effects;
        }
        self.drop_command();
        if let Some(&command) = self.keys.get(&self.pending) {
            self.pending.clear();
            return self.run(command);
        }
        if let Some(command) = self.document_command() {
            self.pending.clear();
            return self.run_plugin_command(&command);
        }
        if self.keys.keys().any(|keys| keys.starts_with(&self.pending))
            || self.starts_document_command()
        {
            return Vec::new();
        }
        if let Some(effects) = self.press_in_guide() {
            return effects;
        }
        if let [Key { shift: true, .. }] = self.pending.as_slice()
            && let Some(&command) = self.keys.get([Key { shift: false, ..key }].as_slice())
        {
            self.pending.clear();
            return self.run_with(command, true);
        }
        self.type_key(key)
    }

    /// Types the character of the pending key, or reports that no command has the keys.
    fn type_key(&mut self, key: Key) -> Vec<Effect> {
        let chord = std::mem::take(&mut self.pending);
        match (chord.as_slice(), key.typed()) {
            ([_], Some(_)) if self.in_documentation() => {
                self.refuse();
                Vec::new()
            }
            ([_], Some(_))
                if self.in_listing()
                    || self.in_plugin_list()
                    || self.in_git_list()
                    || self.is_command_mode() =>
            {
                self.message = format!("{key} is undefined here");
                Vec::new()
            }
            ([_], Some(character)) => {
                self.marking = false;
                self.file_mut().go_to_input();
                let mut effects = self.make_room();
                let change = self.file_mut().type_character(character);
                effects.extend(self.changed([change]));
                effects.extend(self.complete_typed(character));
                effects.extend(self.sign_typed(character));
                effects
            }
            _ if chord.last() == Some(&CANCEL) => Vec::new(),
            _ => {
                self.message = format!("{} is undefined", shown(&chord));
                Vec::new()
            }
        }
    }

    /// Pastes the text of the clipboard, or continues with it if a step waits for it.
    pub fn paste(&mut self, text: &str) -> Vec<Effect> {
        if self.is_late() {
            return Vec::new();
        }
        let text = text.replace("\r\n", "\n");
        match self.put_pasted(Some(&text)) {
            Some(effects) => self.after_paste(effects),
            None => self.paste_text(&text),
        }
    }

    /// Continues without the clipboard, which is empty or cannot be read.
    pub fn paste_nothing(&mut self) -> Vec<Effect> {
        if self.is_late() {
            return Vec::new();
        }
        self.put_pasted(None).map_or_default(|effects| self.after_paste(effects))
    }

    /// Whether the text of the clipboard belongs to a step that `C-g` has ended.
    const fn is_late(&mut self) -> bool {
        let is_late = self.late_texts > 0;
        self.late_texts = self.late_texts.saturating_sub(1);
        is_late
    }

    fn after_paste(&mut self, mut effects: Vec<Effect>) -> Vec<Effect> {
        self.note_copies(&effects);
        effects.extend(self.look_after_panes());
        effects.extend(self.run_queue());
        effects
    }

    /// Whether a file can have the text with a copy of `added` at each cursor.
    fn has_room_for(&mut self, added: &str) -> bool {
        let document = &self.file().document;
        let size = document.text().byte(document.text().len());
        let copies = document.selections().iter().count();
        let has_room =
            size.saturating_add(added.len().saturating_mul(copies)) <= LONGEST_FILE as usize;
        if !has_room {
            self.message = "The text would be too large for a file".into();
        }
        has_room
    }

    fn paste_text(&mut self, text: &str) -> Vec<Effect> {
        self.stop_motion();
        self.kills = Kills::default();
        self.file_mut().follows = true;
        if self.paste_in_prompt(text) {
            let mut effects = self.ask_for_matches();
            effects.extend(self.ask_for_names());
            return effects;
        }
        if self.in_documentation() {
            self.refuse();
            return Vec::new();
        }
        if self.in_pane {
            let grid = self.terminal.as_ref().map(|terminal| &terminal.grid);
            let has_marks = grid.is_some_and(|grid| grid.has_bracketed_paste);
            return self.type_in(pasted(text, has_marks));
        }
        if !self.has_room_for(text) {
            return Vec::new();
        }
        self.close_list();
        self.file_mut().go_to_input();
        let document = &mut self.files[self.current].document;
        document.end_step();
        let has_own = document.selections().iter().count() == self.pieces.len();
        let change = if has_own && joined(&self.pieces) == text {
            document.insert_each(&self.pieces)
        } else {
            document.insert(text)
        };
        document.end_step();
        self.marking = false;
        self.changed([change])
    }

    pub fn receive(&mut self, reply: Reply) -> Vec<Effect> {
        let mut effects = self.receive_one(reply);
        effects.extend(self.look_after_panes());
        if !self.queue.is_empty() {
            effects.extend(self.run_queue());
        }
        effects
    }

    fn receive_one(&mut self, reply: Reply) -> Vec<Effect> {
        let waiting = self.waiting.remove(&reply.id);
        self.note_end(waiting.as_ref());
        if reply.result.is_err() && waiting.as_ref().is_some_and(Waiting::shows_file) {
            self.drop_keys();
        }
        match (waiting, reply.result) {
            (Some(Waiting::Lookup(lookup)), result) => return self.receive_lookup(lookup, result),
            (Some(Waiting::Entries { revision }), result) => {
                return self.receive_entries(reply.id, revision, result);
            }
            (Some(Waiting::Import { file, revision, step }), result) => {
                return self.receive_import(file, revision, step, result);
            }
            (Some(Waiting::Open(opening)), result) => return self.receive_opening(opening, result),
            (Some(Waiting::Folder(reading)), result) => {
                return self.receive_folder(reading, result);
            }
            (Some(Waiting::Standings { listing }), result) => {
                self.receive_standings(&listing, result);
            }
            (Some(Waiting::Preview { path }), result) => {
                return self.receive_preview(&path, result);
            }
            (Some(Waiting::Plan(task)), result) => return self.receive_plan(task, result),
            (Some(Waiting::Work { task, steps }), result) => {
                return self.receive_work(task, steps, result);
            }
            (Some(Waiting::TakeBack { work }), result) => {
                return self.receive_undo(work, result);
            }
            (Some(Waiting::Changes { rewrite, revisions }), result) => {
                return self.receive_changes(&rewrite, &revisions, result);
            }
            (Some(Waiting::Save { file, step }), result) => {
                let is_saved = result.is_ok();
                let mut effects = self.receive_save(file, step, result);
                effects.extend(self.run_after_save(file, is_saved));
                effects.extend(self.quit_after(reply.id, is_saved));
                return effects;
            }
            (Some(Waiting::SaveAs { file, path, revision, step }), result) => {
                return self.receive_save_as(file, path, (revision, step), result);
            }
            (Some(Waiting::CurrentFolder), Ok(Answer::Folder(folder))) => {
                self.receive_current_folder(folder);
            }
            (Some(Waiting::Names { folder }), result) => {
                return self.receive_names(&folder, result);
            }
            (Some(Waiting::ProjectFiles { folder, all }), result) => {
                return self.receive_files(&folder, all, result);
            }
            (Some(Waiting::Results { search }), result) => {
                return self.receive_results(search, result);
            }
            (Some(Waiting::Reload { file, revision, reverts }), result) => {
                return self.receive_reload(file, revision, reverts, result);
            }
            (Some(Waiting::Format { file, revision, text, step }), result) => {
                return self.receive_format(file, revision, &text, step, result);
            }
            (Some(Waiting::Link(place)), result) => return self.receive_link(place, result),
            (Some(Waiting::Environments { file }), result) => {
                self.receive_environments(file, result);
            }
            (Some(Waiting::Environment { file, folder }), result) => {
                self.receive_environment(file, folder, result);
            }
            (Some(Waiting::Plugins), result) => return self.receive_lacking(result),
            (Some(Waiting::StartPlugin { plugin, command }), result) => {
                return self.receive_start(&plugin, command, result);
            }
            (Some(Waiting::ProjectFor { plugin, command, cursor }), result) => {
                return self.receive_project(&plugin, command, cursor, result);
            }
            // An edit can reach a new host before the file is open there.
            (Some(Waiting::GivenUp), _) | (None, Err(Problem::UnknownFile)) => {}
            (Some(Waiting::Stage { file, name }), result) => {
                self.receive_stage(file, name, result);
            }
            (Some(Waiting::Trust { has_subfolders, is_typed }), Ok(Answer::Path(folder))) => {
                return self.receive_trust(folder, has_subfolders, is_typed);
            }
            (Some(Waiting::Commit { file, message }), result) => {
                self.receive_commit(file, message, result);
            }
            (Some(Waiting::Git(call)), result) => return self.receive_git(reply.id, call, result),
            (Some(Waiting::Terminal), result) => return self.receive_terminal(&result),
            (Some(Waiting::Program), result) => return self.receive_program(result),
            (Some(Waiting::LastProgram), result) => return self.receive_last_program(result),
            (Some(Waiting::Output), result) => self.receive_output(result),
            (Some(Waiting::Test { file, command }), result) => {
                return self.receive_test(file, command, result);
            }
            (Some(Waiting::Code), result) => return self.receive_code(result),
            // Only an edit gets this response without a waiting call.
            (None, Err(Problem::OutOfSync { file })) => return self.replace_text(reply.id, file),
            (_, Err(problem)) => self.message = explain(&problem),
            (_, Ok(_)) => {}
        }
        Vec::new()
    }

    fn receive_opening(
        &mut self,
        opening: Opening,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        match (opening, result) {
            (Opening::Moved { file: old }, Ok(Answer::Opened { file, path, text })) => {
                self.receive_moved(old, file, path, &text)
            }
            (Opening::Canceled, result) => self.close_canceled(&result),
            (Opening::Restored { file }, result) => self.receive_restored(file, result),
            (Opening::Again { file: old }, Ok(Answer::Opened { file, path, text })) => {
                self.receive_again(old, file, path, &text)
            }
            (Opening::Again { file }, result) => {
                self.miss_again(file, &result);
                Vec::new()
            }
            (opening, Ok(Answer::Opened { file, path, text })) => {
                self.receive_opened(opening, file, path, &text)
            }
            (opening, result) if opening.is_part() => self.miss_opened(opening, &result),
            (Opening::Show, Ok(Answer::Folder(folder))) => self.show_folder(folder, None),
            (_, result) => {
                if let Err(problem) = result {
                    self.message = explain(&problem);
                }
                Vec::new()
            }
        }
    }

    /// Ignores the pending responses that open a prompt. After another key, the prompt would receive
    /// input for the file.
    fn drop_late_lists(&mut self) {
        for waiting in self.waiting.values_mut() {
            if let Waiting::Lookup(
                Lookup::Actions { .. } | Lookup::References { .. } | Lookup::Symbols { .. },
            ) = waiting
            {
                *waiting = Waiting::GivenUp;
            }
        }
    }

    fn receive_lookup(&mut self, lookup: Lookup, result: Result<Answer, Problem>) -> Vec<Effect> {
        match lookup {
            Lookup::Title(here) => self.receive_title(here, result),
            Lookup::Documentation(here) => return self.receive_documentation(here, result),
            Lookup::Colors { cover, code } => self.receive_colors(cover, &code, result),
            Lookup::Signature(argument) => return self.receive_signature(argument, result),
            Lookup::Definition { here, revisions } => {
                return self.receive_definition(here, &revisions, result);
            }
            Lookup::References { here, revisions } => {
                self.receive_references(here, revisions, result);
            }
            Lookup::Symbols { here, revisions } => self.receive_symbols(here, revisions, result),
            Lookup::ProjectSymbols { query, revisions } => {
                return self.receive_matches(&query, revisions, result);
            }
            Lookup::Actions { here, only_fixes } => {
                return self.receive_actions(here, only_fixes, result);
            }
            Lookup::Outcome { action, revisions } => {
                self.receive_outcome(action, revisions, result);
            }
            Lookup::SyntaxNodes(here) => self.receive_syntax_nodes(here, result),
        }
        Vec::new()
    }

    fn receive_opened(
        &mut self,
        opening: Opening,
        file: FileId,
        path: String,
        text: &str,
    ) -> Vec<Effect> {
        let count = self.files.len();
        let (index, mut effects) = self.add(file, path, text);
        let added = (self.files.len() > count).then_some(file);
        match opening {
            Opening::Show if self.prompt.is_some() => {
                self.late = Some(self.files[index].path().to_owned());
            }
            Opening::Show => self.show(index),
            Opening::Definition { here, position } => self.jump(here, index, position, 0),
            Opening::Link(place) => self.go_to_place(index, place),
            Opening::Conflict => self.go_to_conflict(index),
            Opening::Match { position } => self.go_to_match_in(index, position),
            Opening::Found { path } => effects.extend(self.found_opened(&path, added)),
            Opening::Rewrite { change, rewrite, .. } => {
                effects.extend(self.rewrite_opened(index, &change, &rewrite));
            }
            Opening::Followed { plugin, request } => {
                effects.extend(self.report_document(&plugin, request, index));
            }
            Opening::Moved { .. }
            | Opening::Again { .. }
            | Opening::Restored { .. }
            | Opening::Canceled => {}
        }
        effects
    }

    /// Reports that a file did not open to the work that needs it.
    fn miss_opened(&mut self, opening: Opening, result: &Result<Answer, Problem>) -> Vec<Effect> {
        match opening {
            Opening::Rewrite { path, rewrite, .. } => self.rewrite_missed(&path, &rewrite),
            Opening::Found { path } => self.found_missed(&path, result.as_ref().err()),
            Opening::Followed { plugin, request } => {
                let reason = result.as_ref().map_or_else(explain, |_| "This is not a file".into());
                return self.miss_document(&plugin, request, reason);
            }
            _ => {}
        }
        Vec::new()
    }

    /// Returns the language servers of a file for the mode line.
    fn server_marks(&self, file: &File) -> Vec<ServerMark> {
        let mark = |(program, service): &(String, Service)| {
            let state = match service {
                Service::Server(id) if self.ended.is_none() => {
                    Some(self.servers.get(id).copied().unwrap_or(ServerState::Starting))
                }
                _ => None,
            };
            ServerMark::new(program, *service, state)
        };
        file.services.values().map(mark).collect()
    }

    /// Handles an event, which the host sends without a request.
    pub fn hear(&mut self, event: Event) -> Vec<Effect> {
        let mut effects = Vec::new();
        match event {
            Event::Colors { file, edits, first, removed, lines } => {
                if let Some(index) = self.index(file) {
                    self.files[index].colors.receive(edits, first, removed, lines);
                }
            }
            Event::Faults { file, index: server, edits, faults } => {
                if let Some(index) = self.index(file) {
                    self.files[index].receive_faults(server, edits, faults);
                }
            }
            Event::Kept { file, has_windows_line_ends, is_read_only } => {
                if let Some(index) = self.index(file) {
                    self.files[index].kept = Kept { has_windows_line_ends, is_read_only };
                }
            }
            Event::DiskChanged { file, is_gone } => effects = self.hear_disk(file, is_gone),
            Event::New { file, folder } => self.hear_new(file, folder),
            Event::Branch { file, branch } => {
                if let Some(index) = self.index(file) {
                    self.files[index].branch = branch;
                }
            }
            Event::Differences { file, edits, differences } => {
                if let Some(index) = self.index(file) {
                    self.files[index].receive_differences(edits, differences);
                }
            }
            Event::Language { file, language } => {
                if let Some(index) = self.index(file) {
                    let file = &mut self.files[index];
                    if language.is_none() {
                        file.services.clear();
                    }
                    file.language = language;
                }
            }
            Event::Service { file, index: server, program, service } => {
                if let Some(index) = self.index(file) {
                    self.files[index].services.insert(server, (program, service));
                }
            }
            Event::ServerState { server, state } => drop(self.servers.insert(server, state)),
            Event::Asks { plugin, name, programs } => {
                self.raise(Question::Run { plugin, name, programs });
            }
            Event::AsksTrust { project, program } => {
                self.raise(Question::Trust { project, program });
            }
            Event::Terminal { terminal: id, grid } => {
                // The first frames can arrive before the response with the terminal ID.
                if let Some(terminal) = &mut self.terminal
                    && terminal.id.is_none_or(|own| own == id)
                {
                    terminal.show(grid, &self.positions);
                }
            }
            Event::Ended { terminal: id } => {
                // A shell can end before the response with its terminal ID arrives.
                let is_own = |own: TerminalId| own == id;
                if self.terminal.as_ref().is_some_and(|terminal| terminal.id.is_none_or(is_own)) {
                    self.close_terminal();
                }
            }
            Event::PluginWaits { plugin } => effects = self.find_plugin(&plugin),
            Event::FromPlugin { plugin, message } => effects = self.hear_plugin(&plugin, &message),
            Event::PluginEnded { plugin, reason } => self.lose_plugin(&plugin, &reason),
            Event::Notice(notice) => self.message = notice,
        }
        effects.extend(self.look_after_panes());
        effects
    }

    /// Sends the new terminal its size, and the input that has waited for its start.
    fn receive_terminal(&mut self, result: &Result<Answer, Problem>) -> Vec<Effect> {
        if let Err(problem) = result {
            self.close_terminal();
            self.message = explain(problem);
        }
        let Ok(Answer::Terminal { terminal: id }) = *result else { return Vec::new() };
        let Some(terminal) = &mut self.terminal else { return Vec::new() };
        terminal.id = Some(id);
        let has_early = !terminal.early.is_empty();
        let early = Call::Type { terminal: id, bytes: std::mem::take(&mut terminal.early) };
        let run = terminal.waiting.take().map(|input| input.call(id));
        let calls = has_early.then_some(early).into_iter().chain(run);
        let mut effects: Vec<_> = self.resize_terminal().into_iter().collect();
        effects.extend(calls.map(|call| self.send(call, Waiting::Nothing)));
        effects
    }

    fn close_terminal(&mut self) {
        if self.cover == Some(Cover::Output) && self.covering().is_none() {
            self.cover = None;
        }
        let is_covered = self.cover.is_some() || self.prompt.as_ref().is_some_and(Prompt::has_pane);
        // Without the name of the program, the editor still quits after the response.
        self.prompt.take_if(|Prompt { purpose, .. }| {
            matches!(
                purpose,
                Purpose::EndTerminal { .. } | Purpose::QuitWithProgram { program: Some(_) }
            )
        });
        let terminal = self.terminal.take();
        let terminal = terminal.filter(|terminal| !is_covered && !terminal.is_hidden);
        self.leaving = terminal.map(|Terminal { grid, links, .. }| {
            let height = self.pane_height();
            Pane::Terminal(TerminalPane { grid, links, height, is_active: self.in_pane })
        });
        self.in_pane &= self.cover.is_some();
        self.file_mut().follows = true;
    }

    fn open_terminal(&mut self) -> Vec<Effect> {
        self.cover = None;
        self.in_pane = true;
        self.start_terminal()
    }

    /// Starts a shell, unless one is already running.
    fn start_terminal(&mut self) -> Vec<Effect> {
        if let Some(terminal) = &mut self.terminal {
            if std::mem::take(&mut terminal.is_hidden) {
                self.leaving = None;
            }
            return Vec::new();
        }
        let (rows, cells) = self.terminal_size();
        self.terminal = Some(Terminal { rows, cells, ..Terminal::default() });
        self.leaving = None;
        let file = self.file().id();
        // The host only has the folders of files, and not the one that a listing or the Git view shows.
        let folder = if file.is_none() { self.folder().map(str::to_owned) } else { None };
        vec![self.send(Call::StartTerminal { file, folder, rows, cells }, Waiting::Terminal)]
    }

    /// Requests the name of the program that runs in the terminal. The prompt opens before the
    /// response, so that no key reaches the program in the meantime.
    fn ask_for_program(&mut self) -> Vec<Effect> {
        let Some(terminal) = self.terminal.as_ref().and_then(|terminal| terminal.id) else {
            self.message = "The terminal is still starting".into();
            return Vec::new();
        };
        self.ask(String::new(), Purpose::EndTerminal { program: None });
        vec![self.send(Call::Program { terminal }, Waiting::Program)]
    }

    fn receive_program(&mut self, result: Result<Answer, Problem>) -> Vec<Effect> {
        let waits = Purpose::EndTerminal { program: None };
        if self.prompt.as_ref().is_none_or(|prompt| prompt.purpose != waits) {
            return Vec::new();
        }
        self.prompt = None;
        match result {
            Ok(Answer::Program(Some(program))) => {
                let label = format!("{program} is running in the terminal. Stop it? (y/n) ");
                self.ask(label, Purpose::EndTerminal { program: Some(program) });
                Vec::new()
            }
            Ok(_) => self.end_terminal(),
            Err(problem) => {
                self.message = explain(&problem);
                Vec::new()
            }
        }
    }

    /// Ends the shell. The pane closes when the host reports that the shell has ended.
    fn end_terminal(&mut self) -> Vec<Effect> {
        let Some(terminal) = self.terminal.as_ref().and_then(|terminal| terminal.id) else {
            return Vec::new();
        };
        vec![self.send(Call::EndTerminal { terminal }, Waiting::Nothing)]
    }

    fn type_in(&mut self, code: String) -> Vec<Effect> {
        let Some(terminal) = &mut self.terminal else { return Vec::new() };
        let Some(id) = terminal.id else {
            terminal.early.extend(code.into_bytes());
            return Vec::new();
        };
        let call = Call::Type { terminal: id, bytes: code.into_bytes() };
        vec![self.send(call, Waiting::Nothing)]
    }

    /// Returns the diagnostic at the cursor for the minibuffer, with the number of the others on the
    /// line. A long message is truncated, so that the number stays visible.
    fn fault_here(&self) -> Option<String> {
        let (message, others) = self.file().fault_here()?;
        if others == 0 {
            return Some(message);
        }
        let more = format!(" (+{others} more)");
        Some(cut(&message, self.size.1.saturating_sub(length(&more))) + &more)
    }

    fn next_fault(&mut self) {
        match self.file().next_fault() {
            Some(cursor) => {
                self.tracker.glide();
                self.tracker.pulse();
                self.file_mut().document.select(&Selections::new(vec![cursor]));
            }
            None => self.message = "No errors or warnings".into(),
        }
    }

    /// Runs a command, which ends a search like the key of the command.
    pub fn run(&mut self, command: Command) -> Vec<Effect> {
        self.end_search();
        self.run_with(command, false)
    }

    fn run_with(&mut self, command: Command, extend: bool) -> Vec<Effect> {
        if command.needs_user() && self.macros.is_running() {
            self.end_macro(&format!("A macro cannot run {}", command.name()));
            return Vec::new();
        }
        if let Some(effects) = self.run_in_documentation(command) {
            return effects;
        }
        if self.in_terminal() && self.cover.is_none() && command.needs_cursor() {
            self.message = SWITCH.into();
            return Vec::new();
        }
        if let Some(effects) = self.run_in_list(command, extend) {
            return effects;
        }
        if !command.is_deletion() {
            self.close_list();
        }
        let is_scroll = command.is_scroll();
        if is_scroll && !self.in_documentation() {
            self.tracker.glide();
        }
        let Focused { document, view, .. } = self.focused();
        let motion = match command {
            Command::PageUp => view.page_up(document),
            Command::PageDown => view.page_down(document),
            _ => match command.motion() {
                Some(motion) => motion,
                None => return self.run_other(command),
            },
        };
        let extend = extend || *self.focused().marking;
        let reads = self.in_documentation();
        if let Some(covering) = self.covering_mut().filter(|_| reads) {
            covering.move_to(motion, extend);
        } else {
            self.file_mut().move_cursors(motion, extend);
        }
        Vec::new()
    }

    fn run_other(&mut self, command: Command) -> Vec<Effect> {
        match command {
            Command::OpenFile => return self.ask_in_folder("Open file: ", Purpose::OpenFile),
            Command::OpenInProject => return self.ask_for_project_file(),
            Command::SearchProject => self.ask_for_project_search(false),
            Command::ReplaceInProject => self.ask_for_project_search(true),
            Command::OpenMatch => return self.go_to_found(),
            Command::Dired => return self.ask_in_folder("Dired: ", Purpose::ListFolder),
            Command::DiredJump => return self.list_around(),
            command if command.needs_listing() => return self.run_in_listing(command),
            Command::QuitView => self.quit_view(),
            Command::SwitchFile => self.ask_for_file(),
            Command::CloseFile if self.in_documentation() => return self.drop_documentation(),
            Command::CloseFile if self.in_pane => return self.ask_for_program(),
            Command::CloseFile => return self.ask_about_code(),
            Command::RunCommand => self.ask("M-x ".into(), Purpose::RunCommand),
            Command::Save => return self.save_current(),
            Command::SaveAs => return self.ask_for_path(),
            Command::Revert => return self.ask_to_revert(),
            Command::SaveAll => return self.save_all(),
            Command::RecoverFiles => return self.look_for_unsaved(),
            Command::RestoreSession => return vec![Effect::Journal(JournalJob::ReadSession)],
            Command::StageFile => return self.stage(),
            Command::Commit => {
                let file = self.file().id();
                self.ask("Commit message: ".into(), Purpose::Commit { file });
            }
            Command::OpenLink => return self.open_link(),
            Command::RunTest | Command::RunTests => return self.test(command),
            Command::Accept => return self.say_yes(),
            Command::Refuse => return self.say_no(),
            command if command.is_for_git_view() => return self.run_in_git(command),
            command if command.is_for_plugins() => return self.run_for_plugins(command),
            Command::SelectTheme => return self.ask_for_look("Theme: ", Purpose::SelectTheme),
            Command::SelectModeLine => {
                return self.ask_for_look("Mode line: ", Purpose::SelectModeLine);
            }
            Command::SelectKeys => return self.ask_for_look("Keys: ", Purpose::SelectKeys),
            Command::SelectEnvironment => return self.ask_for_environment(),
            Command::RunCode => return self.run_code(),
            Command::TrustFolder => return self.ask_for_trusted_folder(),
            Command::OpenTerminal => return self.open_terminal(),
            Command::ReadTerminal => return self.read_terminal(),
            command if command.is_for_panes() => self.run_on_panes(command),
            Command::Undo if self.has_own_undo() => return self.undo_in_view(),
            Command::Quit => return self.ask_to_quit(),
            Command::SaveAndQuit => return self.save_and_quit(),
            Command::Cancel => {
                self.places = None;
                let Focused { document, marking, .. } = self.focused();
                *marking = false;
                let cursor = Selection::cursor(document.selections().cursor());
                document.select(&Selections::new(vec![cursor]));
            }
            Command::SetMark => {
                let Focused { document, marking, .. } = self.focused();
                *marking = true;
                let cursors = document.selections().iter();
                let cursors = cursors.map(|selection| Selection::cursor(selection.head)).collect();
                document.select(&Selections::new(cursors));
            }
            Command::SelectAll => {
                let document = self.focused().document;
                let all = Selection { anchor: 0, head: document.text().len() };
                document.select(&Selections::new(vec![all]));
            }
            Command::WrapLines => self.wrap_lines(),
            Command::GrowSelection => return self.grow_selection(),
            Command::ShrinkSelection => self.shrink_selection(),
            Command::GoToLine => self.ask_for_line(),
            Command::GoToLetters => self.ask_for_letters(),
            Command::Search => self.ask_for_search(true),
            Command::Replace => self.ask_for_replacement(),
            Command::SearchBackward => self.ask_for_search(false),
            Command::Define => return self.define(),
            Command::Describe => return self.ask_for_documentation(),
            Command::Rename => self.ask_for_name(),
            Command::Actions => return self.ask_for_actions(false),
            Command::Fix => return self.ask_for_actions(true),
            Command::References => return self.ask_for_references(),
            Command::GoToSymbol => return self.ask_for_symbols(),
            Command::SearchSymbols => self.search_symbols(),
            Command::GoBack | Command::GoForward => self.go_along(command == Command::GoBack),
            Command::NextFault => self.next_fault(),
            Command::SolveConflict => self.ask_about_conflict(),
            Command::CursorAbove | Command::CursorBelow => self.add_cursor(command),
            Command::Copy => {
                *self.focused().marking = false;
                let pieces = self.copied();
                return self.copy_pieces(pieces).into_iter().collect();
            }
            Command::Paste => return vec![Effect::Paste],
            Command::Comment => return self.toggle_comment(),
            _ => return self.edit(command),
        }
        Vec::new()
    }

    fn edit(&mut self, command: Command) -> Vec<Effect> {
        self.marking = false;
        let replaces = self.replaces();
        let document = &mut self.file_mut().document;
        let change = match command {
            Command::Cut => {
                let (pieces, change) = document.cut();
                let mut effects = self.changed([change]);
                effects.extend(self.copy_pieces(pieces));
                return effects;
            }
            Command::CutToEndOfLine => return self.kill_line(),
            Command::Undo | Command::Redo => {
                let is_undo = command == Command::Undo;
                let step = self.file().document.step();
                let changes = if self.in_results() {
                    self.undo_in_results(is_undo)
                } else if is_undo {
                    self.file_mut().document.undo()
                } else {
                    self.file_mut().document.redo()
                };
                self.places = None;
                self.note_place(&changes);
                let is_changed = !changes.is_empty();
                let mut effects = self.changed(changes);
                if is_changed {
                    self.leave_old_selection(is_undo);
                }
                effects.extend(self.follow_disk_again(self.current));
                effects.extend(self.follow_in_other_files(step));
                return effects;
            }
            Command::DeleteLeft if replaces => return self.restore_replaced(),
            Command::DeleteLeft => document.delete_backward(),
            Command::DeleteRight => document.delete_forward(),
            Command::DeleteWordLeft => document.delete_word_backward(),
            Command::DeleteWordRight => document.delete_word_forward(),
            Command::Indent => self.file_mut().indent(),
            Command::Outdent => self.file_mut().outdent(1),
            _ => self.file_mut().new_line(),
        };
        let mut effects = self.changed([change]);
        if command.is_deletion() {
            effects.extend(self.complete(false));
        }
        effects
    }

    /// Cuts to the end of the line, and copies it together with the text of the commands of the same
    /// kind directly before.
    fn kill_line(&mut self) -> Vec<Effect> {
        let (pieces, change) = self.file_mut().kill_line();
        let mut effects = self.changed([change]);
        self.kills.has_continued = true;
        if pieces.iter().all(String::is_empty) {
            return effects;
        }
        let own = &mut self.kills.pieces;
        if own.len() == pieces.len() {
            own.iter_mut().zip(&pieces).for_each(|(own, piece)| own.push_str(piece));
        } else if own.is_empty() {
            *own = pieces;
        } else {
            // Some of the cursors have become one.
            *own = vec![joined(own) + &joined(&pieces)];
        }
        let own = own.clone();
        effects.extend(self.copy_pieces(own));
        effects
    }

    /// Returns the effect that copies the text of each cursor, or `None` without any text.
    fn copy_pieces(&mut self, pieces: Vec<String>) -> Option<Effect> {
        let text = joined(&pieces);
        if pieces.iter().all(String::is_empty) {
            return None;
        }
        self.pieces = if pieces.len() > 1 { pieces } else { Vec::new() };
        Some(Effect::Copy(text))
    }

    /// Comments out the selected lines, or uncomments them.
    fn toggle_comment(&mut self) -> Vec<Effect> {
        self.marking = false;
        let Some(change) = self.file_mut().toggle_comment() else {
            self.message = "No plugin defines a comment prefix for this file".into();
            return Vec::new();
        };
        self.changed([change])
    }

    fn wrap_lines(&mut self) {
        let name = self.file().label().to_owned();
        self.message = match self.file_mut().toggle_wrap() {
            Some(true) => format!("The long lines of {name} are wrapped"),
            Some(false) => format!("The long lines of {name} scroll to the side"),
            None => format!("The lines of {name} cannot be wrapped"),
        };
        // The kept columns are only right for the old rows.
        self.modes.columns = modal::Columns::default();
    }

    fn add_cursor(&mut self, command: Command) {
        let motion = if command == Command::CursorAbove { Motion::Up } else { Motion::Down };
        let Focused { document, view, .. } = self.focused();
        let mut moved = document.clone();
        view.move_to(&mut moved, motion, false);
        let all = document.selections().iter().chain(moved.selections().iter()).collect();
        document.select(&Selections::new(all));
    }

    fn changed(&mut self, changes: impl IntoIterator<Item = Change>) -> Vec<Effect> {
        self.changed_in(self.current, changes)
    }

    fn changed_in(
        &mut self,
        index: usize,
        changes: impl IntoIterator<Item = Change>,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let changes: Vec<_> = changes.into_iter().filter(|change| !change.is_empty()).collect();
        for change in &changes {
            self.files[index].follow(change);
            for position in self.files[index].names.values_mut() {
                *position = change.map(*position, Side::After);
            }
            if index == self.current {
                self.follow(change);
                self.follow_typing(change);
            }
            if let Some(file) = self.files[index].id() {
                let jumps = self.back.iter_mut().chain(&mut self.forward);
                for (_, position) in jumps.filter(|(place, _)| *place == file) {
                    *position = change.map(*position, Side::After);
                }
                let call = Call::Edit { file, change: change.clone() };
                effects.push(self.send(call, Waiting::Nothing));
            }
        }
        if index == self.current && !effects.is_empty() {
            self.edited = self.here();
        }
        if !changes.is_empty() {
            self.follow_file(index, &changes);
            effects.extend(self.follow_results(index, &changes));
        }
        effects
    }

    /// Updates the positions of the completion list, of its pending request, of the tab stops and
    /// of the call with a signature after a change.
    fn follow(&mut self, change: &Change) {
        if let Some(list) = &mut self.list {
            list.follow(change);
        }
        if let Some(asked) = &mut self.asked {
            asked.start = change.map(asked.start, Side::Before);
        }
        if let Some(places) = &mut self.places {
            places.follow(change);
        }
        if let Some((argument, _)) = &mut self.signature {
            argument.place.start = change.map(argument.place.start, Side::After);
        }
    }

    /// Applies a change that was not typed, such as formatting. The row from [`View::keep_row`] keeps
    /// its place. The change can join an undo step.
    fn change(&mut self, index: usize, change: &Change, joins: Option<usize>) -> Vec<Effect> {
        let file = &mut self.files[index];
        let (old, cursor) = (file.document.text().clone(), file.cursor());
        let mut view = file.view.clone();
        let change = file.document.change(change, joins);
        let effects = self.changed_in(index, [change.clone()]);
        let file = &mut self.files[index];
        view.keep_row(cursor, &change, [&old, file.document.text()], &file.view);
        file.view = view;
        if index == self.current {
            self.follow_in_search(&change, &old);
        }
        effects
    }

    fn send(&mut self, call: Call, waiting: Waiting) -> Effect {
        let id = self.next_call;
        self.next_call += 1;
        if let Some(reason) = &self.ended {
            self.message.clone_from(reason);
            return Effect::Send(Request { id, call });
        }
        if !matches!(waiting, Waiting::Nothing) {
            self.waiting.insert(id, waiting);
        }
        Effect::Send(Request { id, call })
    }
}

/// Replaces each tab in the input of a prompt with spaces, for the minibuffer.
fn spaced(input: &str) -> String {
    input.replace('\t', "    ")
}

/// The keys that the editor handles itself while the terminal has the keyboard focus.
const KEPT: [Key; 3] = [
    Key { control: true, ..Key::character('x') },
    Key { alt: true, ..Key::character('x') },
    Key { control: true, shift: true, ..Key::character('v') },
];

pub(crate) const CANCEL: Key =
    Key { control: true, alt: false, shift: false, name: Name::Character('g') };

fn shown(keys: &[Key]) -> String {
    keys.iter().map(Key::to_string).collect::<Vec<_>>().join(" ")
}

fn explain(problem: &Problem) -> String {
    match problem {
        Problem::Version { host } => format!("The host uses protocol version {host}"),
        Problem::NoHello => "The host requires a handshake first".into(),
        Problem::UnknownFile => "The file is not open on the host".into(),
        Problem::UnknownTerminal => "The terminal is not open on the host".into(),
        Problem::UnknownPlugin => "The plugin is not active on the host".into(),
        Problem::NoInterpreter => "No active plugin can run code from this file".into(),
        Problem::NoCode => "No code at the cursor".into(),
        Problem::PartOfCode => "The line starts a block. Select the whole block to run it".into(),
        Problem::NoEnvironment { folder } => format!("{folder} is not an environment"),
        Problem::NotAllowed { name, programs, .. } => {
            format!("The {name} plugin is not allowed to run {}", list(programs, "or"))
        }
        Problem::RightsMissing { name, .. } => format!("{name} does not have all of its rights"),
        Problem::NotTrusted { project, .. } => {
            format!("The folder {} is not trusted", project.folder)
        }
        Problem::NoServer => "No language server is ready for this file".into(),
        Problem::Outdated => "The request expired, because of an edit or a timeout".into(),
        Problem::NotText => "The file is not UTF-8 text".into(),
        Problem::BadChange => "The host rejected an invalid change".into(),
        Problem::OutOfSync { .. } => "The host has an older version of this file".into(),
        Problem::ChangedOnDisk => "The file changed on disk".into(),
        Problem::Exists => "The file already exists".into(),
        Problem::Stopped => "Stopped".into(),
        Problem::GitFailed { reason, .. } => reason.clone(),
        Problem::System(text) => text.clone(),
    }
}
