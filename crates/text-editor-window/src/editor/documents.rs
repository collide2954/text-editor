//! The open files that the plugins follow, with the blocks and the texts that the plugins add to them.

use std::collections::BTreeMap;
use std::ops::Range;

use text_editor_interface::text::plain_name;
use text_editor_interface::{
    Block, BlockId, Button, Document, DocumentEvent, DocumentId, DocumentPlace, Outcome, Problem,
    RequestId, TextEdit, ToPlugin,
};
use text_editor_protocol::{Call, FileId};
use text_editor_text::{Change, Edit, Selection, Side};

use super::plugin_code::number;
use super::{Editor, Effect, Opening, Waiting};
use crate::file::File;
use crate::path;
use crate::plugins::Code;
use crate::screen::Row;

/// The open files that a plugin has received.
#[derive(Debug, Default)]
pub(super) struct Followed {
    files: BTreeMap<FileId, Told>,
    shown: Option<(Option<FileId>, u16)>,
}

/// The state of a file in the last message to a plugin.
#[derive(Debug)]
struct Told {
    path: String,
    revision: u64,
    /// The number of changes since the plugin received the whole text.
    changes: u32,
    is_saved: bool,
}

/// The block of a plugin whose end is visible until the next key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Revealed {
    plugin: String,
    file: FileId,
    block: BlockId,
}

/// The cursor in a file when the user ran a command.
#[derive(Clone, Copy, Debug)]
pub(super) struct Cursor {
    file: FileId,
    revision: u64,
    position: usize,
}

fn id(file: FileId) -> DocumentId {
    DocumentId(file.0.into())
}

fn edits(change: &Change) -> Vec<TextEdit> {
    let edit = |edit: &Edit| TextEdit {
        start: number(edit.range.start),
        end: number(edit.range.end),
        text: edit.text.clone(),
    };
    change.edits().iter().map(edit).collect()
}

/// Whether the code of a plugin can read a file.
fn follows(code: &Code, file: &File) -> bool {
    file.id().is_some() && is_named(code, file.path())
}

/// Whether the manifest of a plugin names the extension of a file.
fn is_named(code: &Code, path: &str) -> bool {
    let extension = path::extension(path::name(path));
    extension.is_some_and(|own| code.files.iter().any(|name| name == own))
}

impl Followed {
    /// Returns the events for everything that is new since the last message, and records it.
    fn update(&mut self, file: &File) -> Vec<DocumentEvent> {
        let Some(own) = file.id() else { return Vec::new() };
        let is_saved = !file.is_modified();
        let told = self.files.get_mut(&own).filter(|told| told.path == file.path());
        let news = told.and_then(|told| Some((file.since(told.revision)?, told)));
        let Some((changes, told)) = news else {
            let told = Told {
                path: file.path().to_owned(),
                revision: file.revision,
                changes: 0,
                is_saved,
            };
            self.files.insert(own, told);
            return vec![DocumentEvent::Opened(Document {
                id: id(own),
                path: file.path().to_owned(),
                text: file.document.text().to_string(),
                is_saved,
            })];
        };
        let event = |change| DocumentEvent::Changed { document: id(own), edits: edits(change) };
        let mut events: Vec<_> = changes.map(event).collect();
        told.revision = file.revision;
        told.changes += number(events.len());
        if told.is_saved != is_saved {
            told.is_saved = is_saved;
            events.push(DocumentEvent::Saved { document: id(own), is_saved });
        }
        events
    }

    /// Returns the revision of a file after a number of changes, or `None` if the plugin has received
    /// the whole text again since then.
    fn revision(&self, file: FileId, changes: u32) -> Option<u64> {
        let told = self.files.get(&file)?;
        told.revision.checked_sub(told.changes.checked_sub(changes)?.into())
    }
}

/// Returns the position of something from a plugin in the present text. The plugin found it in the text of
/// an earlier revision.
fn present(file: &File, revision: u64, position: u32) -> usize {
    let position = usize::try_from(position).unwrap_or(usize::MAX);
    let moved = file.moved(position, revision, Side::After).unwrap_or(position);
    moved.min(file.document.text().len())
}

impl Editor {
    /// Returns the index of a file that a plugin follows.
    fn followed(&self, plugin: &str, document: DocumentId) -> Option<usize> {
        let file = FileId(u32::try_from(document.0).ok()?);
        let running = self.code.running.get(plugin)?;
        self.index(file).filter(|_| running.followed.files.contains_key(&file))
    }

    /// Returns the visible file with its cursor, if the code of a plugin can read it.
    pub(super) fn place_in_document(&self, plugin: &str) -> Option<DocumentPlace> {
        let code = self.code.active.iter().find(|code| code.id == plugin)?;
        let file = Some(self.file()).filter(|file| follows(code, file))?;
        Some(DocumentPlace { document: id(file.id()?), position: number(file.cursor()) })
    }

    pub(super) fn cursor_in_file(&self) -> Option<Cursor> {
        let file = self.file();
        Some(Cursor { file: file.id()?, revision: file.revision, position: file.cursor() })
    }

    /// Returns the place of a cursor after the changes since then, or `None` if the file has closed.
    pub(super) fn place_of_cursor(&self, cursor: Cursor) -> Option<DocumentPlace> {
        let file = &self.files[self.index(cursor.file)?];
        let position = file.moved(cursor.position, cursor.revision, Side::After);
        let position = position.unwrap_or(cursor.position).min(file.document.text().len());
        Some(DocumentPlace { document: id(cursor.file), position: number(position) })
    }

    /// Returns the plugins that have commands for the visible file.
    pub(super) fn plugins_here(&self) -> impl Iterator<Item = &Code> {
        self.plugins_for(self.file())
    }

    fn plugins_for<'a>(&'a self, file: &'a File) -> impl Iterator<Item = &'a Code> {
        self.code.active.iter().filter(move |code| follows(code, file))
    }

    /// Reports the changes of the open files to the plugins that follow them.
    pub(super) fn tell_documents(&mut self) -> Vec<Effect> {
        let mut news = Vec::new();
        for (plugin, running) in &mut self.code.running {
            let code = self.code.active.iter().find(|code| code.id == *plugin);
            let Some(code) = code.filter(|code| !code.files.is_empty()) else { continue };
            let known = &mut running.followed;
            let mut events = Vec::new();
            let is_open = |id: &FileId| {
                let file = self.files.iter().find(|file| file.id() == Some(*id));
                file.is_some_and(|file| follows(code, file))
            };
            let closed: Vec<_> = known.files.keys().copied().filter(|id| !is_open(id)).collect();
            for file in closed {
                known.files.remove(&file);
                events.push(DocumentEvent::Closed { document: id(file) });
            }
            for file in self.files.iter_mut().filter(|file| follows(code, file)) {
                let own = known.update(file);
                if matches!(own.as_slice(), [DocumentEvent::Opened(_)]) {
                    file.buttons.remove(plugin);
                    file.blocks.remove(plugin);
                    file.show_blocks();
                }
                events.extend(own);
            }
            // The current file comes first, and then those in the other panes.
            let current = &self.files[self.current];
            let others = self.files.iter().filter(|file| file.is_visible());
            let mut visible = std::iter::once(current).chain(others);
            let file = visible.find(|file| follows(code, file)).unwrap_or(current);
            let width = u16::try_from(file.view.cells).unwrap_or(u16::MAX);
            let shown = (file.id().filter(|_| follows(code, file)), width);
            if known.shown != Some(shown) {
                known.shown = Some(shown);
                events.push(DocumentEvent::Shown { document: shown.0.map(id), width });
            }
            news.extend(events.into_iter().map(|event| (plugin.clone(), event)));
        }
        let tell =
            |(plugin, event): (String, _)| self.tell_plugin(&plugin, ToPlugin::Document(event));
        news.into_iter().filter_map(tell).collect()
    }

    /// Opens a file behind the visible one for a plugin. The host has checked that it is in a project of
    /// the plugin.
    pub(super) fn open_document(
        &mut self,
        plugin: &str,
        request: RequestId,
        path: String,
    ) -> Vec<Effect> {
        let code = self.code.active.iter().find(|code| code.id == plugin);
        if !code.is_some_and(|code| is_named(code, &path)) {
            return self.answer_call(plugin, request, Err(Problem::NotAllowed));
        }
        if self.code.expected.as_deref() != Some(plugin) {
            let name = path::name(&path);
            let reason = format!("{name} did not open, because you pressed a key");
            return self.miss_document(plugin, request, reason);
        }
        if let Some(index) = self.with_path(&path) {
            return self.report_document(plugin, request, index);
        }
        let opening = Opening::Followed { plugin: plugin.to_owned(), request };
        vec![self.send(Call::Open { path }, Waiting::Open(opening))]
    }

    /// Answers the call of a plugin with a file that is open now.
    pub(super) fn report_document(
        &mut self,
        plugin: &str,
        request: RequestId,
        index: usize,
    ) -> Vec<Effect> {
        // The view gets its size only when the file is visible. A change before that would scroll it.
        let rows = self.file().view.rows;
        let view = &mut self.files[index].view;
        view.rows = view.rows.max(rows);
        // The plugin gets the text first.
        let mut effects = self.tell_documents();
        let document = self.files[index].id().map(id);
        let document = document.filter(|document| self.followed(plugin, *document).is_some());
        let result = document.map(Outcome::Document).ok_or(Problem::NotAllowed);
        effects.extend(self.answer_call(plugin, request, result));
        effects
    }

    /// Answers the call of a plugin with the reason why a file is not open.
    pub(super) fn miss_document(
        &mut self,
        plugin: &str,
        request: RequestId,
        reason: String,
    ) -> Vec<Effect> {
        self.answer_call(plugin, request, Err(Problem::Failed(reason)))
    }

    pub(super) fn answer_call(
        &mut self,
        plugin: &str,
        request: RequestId,
        result: Result<Outcome, Problem>,
    ) -> Vec<Effect> {
        self.tell_plugin(plugin, ToPlugin::Replied { request, result }).into_iter().collect()
    }

    /// Replaces the blocks of a plugin in a file.
    pub(super) fn receive_blocks(
        &mut self,
        plugin: &str,
        document: DocumentId,
        changes: u32,
        blocks: Vec<Block>,
    ) {
        let Some((index, revision)) = self.place_of(plugin, document, changes) else { return };
        let file = &mut self.files[index];
        let blocks = blocks.into_iter();
        let blocks = blocks.map(|own| (present(file, revision, own.position), own)).collect();
        file.blocks.receive(plugin, blocks);
        file.show_blocks();
        self.reveal();
    }

    /// Replaces the buttons that a plugin has added to a file.
    pub(super) fn receive_buttons(
        &mut self,
        plugin: &str,
        document: DocumentId,
        changes: u32,
        buttons: Vec<Button>,
    ) {
        let Some((index, revision)) = self.place_of(plugin, document, changes) else { return };
        let file = &mut self.files[index];
        let buttons = buttons.into_iter();
        let buttons = buttons.map(|own| (present(file, revision, own.position), own)).collect();
        file.buttons.receive(plugin, buttons);
    }

    /// Adds the buttons of the plugins to the rows of the visible file.
    pub(super) fn add_buttons(&self, file: &File, rows: &mut [Row]) {
        let (text, cells) = (file.document.text(), file.view.cells);
        file.buttons.show(rows, text, file.path(), self.plugins_for(file), cells);
    }

    /// Runs the command of the button in a row of the text area. The cursor moves to the end of the line
    /// first, so the command works there.
    pub fn click_button(&mut self, row: usize) -> Vec<Effect> {
        let file = self.file();
        let shown = file.view.shown();
        let row = shown.start + row;
        let mut rows = file.rows(row..row + 1, &self.code.pictures);
        self.add_buttons(file, &mut rows);
        let Some((line, button)) = rows.pop().and_then(|row| Some((row.line, row.button?))) else {
            return Vec::new();
        };
        let end = self.file().document.text().line_end(line - 1);
        let mut effects = self.click_at(Selection::cursor(end));
        // The command would move the prompt out of the way, and the user still types there.
        if let Some(command) = button.command.filter(|_| self.prompt.is_none()) {
            effects.extend(self.run_plugin_command(&command));
        }
        effects
    }

    /// Returns the index and the revision of a file for a message of a plugin.
    fn place_of(&self, plugin: &str, document: DocumentId, changes: u32) -> Option<(usize, u64)> {
        let index = self.followed(plugin, document)?;
        let known = &self.code.running.get(plugin)?.followed;
        Some((index, known.revision(self.files[index].id()?, changes)?))
    }

    /// Scrolls to the end of a block, now and after each change of the blocks, until the next key.
    pub(super) fn reveal_block(&mut self, plugin: &str, document: DocumentId, block: BlockId) {
        if self.code.expected.as_deref() != Some(plugin) {
            return;
        }
        let index = self.followed(plugin, document);
        if let Some(file) = index.and_then(|index| self.files[index].id()) {
            self.code.revealed = Some(Revealed { plugin: plugin.to_owned(), file, block });
            self.reveal();
        }
    }

    fn reveal(&mut self) {
        let Some(Revealed { plugin, file, block }) = &self.code.revealed else { return };
        let Some(index) = self.index(*file) else { return };
        let file = &mut self.files[index];
        if let Some(position) = file.blocks.position(plugin, *block) {
            let line = file.document.text().place(position).line;
            file.view.reveal_end(line, &file.document);
        }
    }

    /// Replaces the texts of a plugin in the mode line of a file.
    pub(super) fn receive_document_status(
        &mut self,
        plugin: &str,
        document: DocumentId,
        texts: &[String; 2],
    ) {
        if let Some(index) = self.followed(plugin, document) {
            let texts = texts.each_ref().map(|text| plain_name(text));
            self.files[index].standings.insert(plugin.to_owned(), texts);
        }
    }

    /// Shows a file at a position for a plugin. `go-back` returns to the last position.
    pub(super) fn go_in(
        &mut self,
        plugin: &str,
        document: DocumentId,
        changes: u32,
        position: u32,
    ) {
        if self.prompt.is_some() || self.code.expected.as_deref() != Some(plugin) {
            return;
        }
        let Some((index, revision)) = self.place_of(plugin, document, changes) else { return };
        let file = &self.files[index];
        let position = present(file, revision, position);
        self.note_jump(self.file().cursor());
        self.go_to(index, position);
    }

    /// Replaces a range of a file for a plugin, if its text is still the one that the plugin has.
    pub(super) fn replace_for_plugin(
        &mut self,
        plugin: &str,
        document: DocumentId,
        changes: u32,
        range: Range<u32>,
        text: &str,
    ) -> Vec<Effect> {
        let code = self.code.active.iter().find(|code| code.id == plugin && code.edits);
        let Some(name) = code.map(|code| code.name.clone()) else { return Vec::new() };
        if self.code.expected.as_deref() != Some(plugin) {
            return Vec::new();
        }
        let Some((index, revision)) = self.place_of(plugin, document, changes) else {
            return Vec::new();
        };
        let file = &self.files[index];
        let place = |position: u32| usize::try_from(position).unwrap_or(usize::MAX);
        let range = place(range.start)..place(range.end);
        if range.start > range.end || range.end > file.document.text().len() {
            return Vec::new();
        }
        if file.revision != revision {
            self.message = format!("The text has changed, so {name} did not edit it");
            return Vec::new();
        }
        if !file.is_visible() {
            self.message = format!("{name} has changed {}", file.name());
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let (start, end) = (range.start, range.start + text.chars().count());
        let is_insertion = range.is_empty();
        let Ok(change) = Change::new(vec![Edit { range, text }]) else { return Vec::new() };
        let effects = self.change(index, &change, None);
        if is_insertion {
            // The cursor continues after the new text, as after typing.
            let document = &mut self.files[index].document;
            let after =
                |own| if own == Selection::cursor(start) { Selection::cursor(end) } else { own };
            let selections = document.selections().map(after);
            document.select(&selections);
        }
        effects
    }

    /// Removes everything that a plugin has added to the files.
    pub(super) fn clear_documents(&mut self, plugin: &str) {
        self.code.revealed.take_if(|revealed| revealed.plugin == plugin);
        for file in &mut self.files {
            file.standings.remove(plugin);
            file.buttons.remove(plugin);
            file.blocks.remove(plugin);
            file.show_blocks();
        }
    }
}
