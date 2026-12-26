//! The state of the views below the file.

use std::collections::BTreeMap;

use text_editor_interface::{DocumentId, FromPlugin, Line, Mirror, Strip, ViewId};

use crate::comparison::Page;
use crate::sheets::Sheet;

/// The open views, each about one file.
#[derive(Default)]
pub struct Panes {
    open: BTreeMap<Sheet, Pane>,
    /// The view that the user has asked for, and whether the cursor moves into it.
    wanted: Option<(Sheet, bool)>,
}

struct Pane {
    document: DocumentId,
    mirror: Mirror,
    /// The pictures beside the ones in the lines.
    beside: Vec<(u32, Strip)>,
    /// Whether the cursor is in the view.
    is_read: bool,
    /// Whether the view shows another file than before.
    is_new: bool,
    /// The item that the view shows, unless the cursor is in it.
    followed: Option<u64>,
}

impl Panes {
    /// Shows a view about a file with the next update. With `takes_focus`, the cursor moves into it.
    pub fn want(&mut self, sheet: Sheet, document: DocumentId, takes_focus: bool) {
        self.wanted = Some((sheet, takes_focus));
        let new = Pane {
            document,
            mirror: Mirror::default(),
            beside: Vec::new(),
            is_read: false,
            is_new: true,
            followed: None,
        };
        self.open.entry(sheet).or_insert(new).turn(document);
    }

    /// Returns the kind of a view and its file.
    pub fn find(&self, view: ViewId) -> Option<(Sheet, DocumentId)> {
        let own = self.open.iter().find(|(sheet, _)| sheet.id() == view);
        own.map(|(sheet, pane)| (*sheet, pane.document))
    }

    /// Whether a view is open for a file.
    pub fn has(&self, sheet: Sheet, document: DocumentId) -> bool {
        self.open.get(&sheet).is_some_and(|pane| pane.document == document)
    }

    /// Records whether the cursor is in a view.
    pub fn read(&mut self, view: ViewId, is_read: bool) {
        if let Some((_, pane)) = self.open.iter_mut().find(|(sheet, _)| sheet.id() == view) {
            pane.is_read = is_read;
        }
    }

    /// Removes a view that the user has closed.
    pub fn remove(&mut self, view: ViewId) -> Option<(Sheet, DocumentId)> {
        let found = self.find(view);
        found.inspect(|(sheet, _)| drop(self.open.remove(sheet)))
    }

    /// Moves the views to another file if they have something about it.
    pub fn turn(&mut self, document: DocumentId, has: impl Fn(Sheet) -> bool) {
        for (_, pane) in self.open.iter_mut().filter(|(sheet, _)| has(**sheet)) {
            pane.turn(document);
        }
    }

    /// Removes the views of files that are not open, and returns the messages for the editor.
    pub fn close(&mut self, is_open: impl Fn(DocumentId) -> bool) -> Vec<FromPlugin> {
        let gone = self.open.extract_if(.., |_, pane| !is_open(pane.document));
        gone.map(|(sheet, _)| FromPlugin::Close { view: sheet.id() }).collect()
    }

    /// Returns the views that need new lines. `has_changed` is whether a file has changed.
    pub fn outdated(&self, has_changed: impl Fn(DocumentId) -> bool) -> Vec<(Sheet, DocumentId)> {
        let is_old = |(_, pane): &(_, &Pane)| pane.is_new || has_changed(pane.document);
        self.open.iter().filter(is_old).map(|(sheet, pane)| (*sheet, pane.document)).collect()
    }

    /// Updates a view, and returns the messages for the editor. While the cursor is not in the view, it
    /// shows the lines with the item `latest`, from the first one as far as they fit.
    pub fn update(
        &mut self,
        sheet: Sheet,
        Page { lines, beside }: Page,
        latest: Option<u64>,
    ) -> Vec<FromPlugin> {
        let Some(pane) = self.open.get_mut(&sheet) else { return Vec::new() };
        pane.is_new = false;
        let place = |line: Option<usize>| line.and_then(|line| u32::try_from(line).ok());
        let is_latest = |line: &Line| latest.is_some() && line.item == latest;
        let last = place(lines.iter().rposition(is_latest));
        let first = place(lines.iter().position(is_latest));
        let new = pane.mirror.update(sheet.view(lines)).into_iter();
        let mut messages: Vec<_> = new
            .map(|message| match message {
                FromPlugin::Open(view) => FromPlugin::OpenBelow(view),
                message => message,
            })
            .collect();
        // A change of the lines removes these pictures from the editor.
        if pane.beside != beside || !messages.is_empty() && !beside.is_empty() {
            pane.beside.clone_from(&beside);
            messages.push(FromPlugin::Strips { view: sheet.id(), strips: beside });
        }
        if !pane.is_read && (!messages.is_empty() || pane.followed != latest) {
            let point = |line| FromPlugin::Point { view: sheet.id(), line, cell: 0 };
            messages.extend([last, first].into_iter().flatten().map(point));
        }
        pane.followed = latest;
        messages
    }

    /// Returns the message that shows the view that the user has asked for.
    pub fn show(&mut self) -> Option<FromPlugin> {
        let (sheet, takes_focus) = self.wanted.take()?;
        let view = sheet.id();
        let is_open = self.open.contains_key(&sheet);
        let message =
            if takes_focus { FromPlugin::Show { view } } else { FromPlugin::Peek { view } };
        is_open.then_some(message)
    }
}

impl Pane {
    fn turn(&mut self, document: DocumentId) {
        self.is_new |= self.document != document;
        self.document = document;
    }
}
