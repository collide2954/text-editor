//! The views of plugins in the pane below the file.

use text_editor_interface::text::width;
use text_editor_interface::{ToPlugin, View, ViewId};
use text_editor_text::Place;

use super::reading::Cover;
use super::{Editor, Effect};
use crate::documentation::{Documentation, DocumentationPane};
use crate::mode::ModeLine;
use crate::plugin_view::{AllPictures, PluginView};

/// A view of a plugin in the pane below the file.
#[derive(Debug)]
pub struct PaneView {
    pub view: PluginView,
    pub text: Documentation,
}

impl PaneView {
    pub fn new(view: PluginView) -> Self {
        let text = Documentation::of_lines(&view.name, &view.text());
        Self { view, text }
    }

    /// Changes the lines. The cursor stays at its item, which keeps its row in the pane.
    pub fn change(&mut self, change: impl FnOnce(&mut PluginView)) {
        let old = self.view.mark(self.text.line());
        change(&mut self.view);
        self.text.replace(&self.view.text(), self.view.find(&old));
    }

    /// Moves the cursor to a cell of a line, and scrolls to it.
    pub fn go_to_cell(&mut self, line: usize, cell: usize) {
        let line = line.min(self.view.height().saturating_sub(1));
        let text = self.text.document.text().line(line).unwrap_or_default();
        self.text.go_to(Place { line, column: column(&text, cell) });
    }

    pub fn pane(&self, is_active: bool, pictures: &AllPictures) -> DocumentationPane {
        let mut pane = self.text.pane(is_active);
        let shown = &self.text.view;
        let cells = shown.left..shown.left.saturating_add(shown.cells);
        self.view.fill_rows(&mut pane.rows, &cells, pictures.get(&self.view.plugin));
        pane.mode = ModeLine { language: self.view.standing(), ..pane.mode };
        pane
    }
}

/// Returns the column of a cell in a line.
pub(super) fn column(line: &str, cell: usize) -> usize {
    let mut end = 0;
    let before = line.chars().take_while(|character| {
        end += width(*character);
        end <= cell
    });
    before.count()
}

impl Editor {
    /// Returns the view of a plugin that covers the terminal.
    pub(super) fn covering_view(&self) -> Option<&PaneView> {
        let Some(Cover::View(number)) = self.cover else { return None };
        self.covers.views.get(&number)
    }

    /// Returns the number of a view in the pane.
    pub(super) fn pane_view(&self, plugin: &str, id: ViewId) -> Option<u64> {
        let is_own = |own: &PaneView| own.view.plugin == plugin && own.view.id == id;
        self.covers.views.iter().find(|(_, own)| is_own(own)).map(|(number, _)| *number)
    }

    /// Adds a view for the pane, or replaces the one with the same ID.
    pub(super) fn open_below(&mut self, plugin: &str, content: View) {
        let id = content.id;
        let content = View { input: None, ..content };
        let (view, _) = PluginView::new(plugin, &self.name_of_plugin(plugin), content);
        self.forget_shown(plugin, id);
        if let Some(old) =
            self.pane_view(plugin, id).and_then(|old| self.covers.views.get_mut(&old))
        {
            old.change(|old| *old = view);
            return;
        }
        let number = self.covers.views.last_key_value().map_or(0, |(number, _)| number + 1);
        self.covers.views.insert(number, PaneView::new(view));
    }

    /// Opens the pane with a view, but the cursor stays in the file. The user keeps a pane with the
    /// keyboard focus, and a description that belongs to a question.
    pub(super) fn peek(&mut self, plugin: &str, id: ViewId) {
        let is_free = !self.in_pane && self.cover != Some(Cover::Trust);
        if let Some(number) = self.pane_view(plugin, id).filter(|_| is_free) {
            self.cover = Some(Cover::View(number));
            self.fit_cover();
            self.file_mut().follows = true;
        }
    }

    /// Moves the cursor in a view to a cell of a line. If the line is visible, no line moves.
    pub(super) fn go_in_pane(&mut self, plugin: &str, id: ViewId, line: usize, cell: usize) {
        let number = self.pane_view(plugin, id);
        if let Some(own) = number.and_then(|number| self.covers.views.get_mut(&number)) {
            own.go_to_cell(line, cell);
        }
    }

    /// Closes a view in the pane, and tells its plugin.
    pub(super) fn close_pane_view(&mut self, number: u64) -> Option<Effect> {
        if self.cover == Some(Cover::View(number)) {
            self.close_documentation();
        }
        let PaneView { view, .. } = self.covers.views.remove(&number)?;
        self.tell_plugin(&view.plugin, ToPlugin::Closed { view: view.id })
    }

    /// Closes the views of a plugin that has ended.
    pub(super) fn lose_pane_views(&mut self, plugin: &str) {
        let own = self.covers.views.iter().filter(|(_, own)| own.view.plugin == plugin);
        let own: Vec<_> = own.map(|(number, _)| *number).collect();
        for number in own {
            drop(self.close_pane_view(number));
        }
    }
}
