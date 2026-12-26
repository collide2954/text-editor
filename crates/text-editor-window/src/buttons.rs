//! The buttons of plugins after the lines of a file. They are not a part of the text.

use text_editor_interface::text::plain_name;
use text_editor_interface::{Button, ButtonIcon};
use text_editor_plugin::LineButton;
use text_editor_text::{Change, Side, Text};

use crate::path;
use crate::plugins::Code;
use crate::screen::{Row, cut, length};

const LONGEST_LABEL: usize = 16;
/// The empty cells between the end of a line and its button.
const GAP: usize = 2;

/// A button in a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowButton {
    pub cell: usize,
    pub icon: Option<ButtonIcon>,
    pub label: String,
    /// The command of a click, or `None` if the label is only a state.
    pub command: Option<String>,
}

impl RowButton {
    /// Returns the width in cells, with one empty cell at each end and two cells for the icon.
    pub fn cells(&self) -> usize {
        2 + if self.icon.is_some() { 2 } else { 0 } + length(&self.label)
    }
}

/// The buttons that the running plugins have added to a file. Each one takes the place of the button
/// from the manifest.
#[derive(Clone, Debug, Default)]
pub struct Buttons(Vec<Placed>);

#[derive(Clone, Debug)]
struct Placed {
    /// The ID of the plugin.
    plugin: String,
    position: usize,
    button: Button,
}

impl Buttons {
    /// Replaces the buttons of a plugin, each with its position in the present text.
    pub fn receive(&mut self, plugin: &str, buttons: Vec<(usize, Button)>) {
        self.remove(plugin);
        self.0.extend(buttons.into_iter().map(|(position, button)| Placed {
            plugin: plugin.to_owned(),
            position,
            button,
        }));
    }

    pub fn remove(&mut self, plugin: &str) {
        self.0.retain(|placed| placed.plugin != plugin);
    }

    /// Moves the buttons with a change of the text.
    pub fn follow(&mut self, change: &Change) {
        for placed in &mut self.0 {
            placed.position = change.map(placed.position, Side::After);
        }
    }

    /// Adds the buttons to the visible rows of a file. `plugins` are those with commands for the file.
    pub fn show<'a>(
        &self,
        rows: &mut [Row],
        text: &Text,
        file: &str,
        plugins: impl Iterator<Item = &'a Code>,
        cells: usize,
    ) {
        let extension = path::extension(path::name(file));
        let is_here =
            |button: &&LineButton| button.files.iter().any(|own| Some(&**own) == extension);
        let plugins: Vec<_> = plugins
            .map(|code| (&code.id, code.buttons.iter().filter(is_here).collect::<Vec<_>>()))
            .collect();
        let placed: Vec<_> =
            self.0.iter().map(|own| (text.place(own.position).line, own)).collect();
        if placed.is_empty() && plugins.iter().all(|(_, buttons)| buttons.is_empty()) {
            return;
        }
        // In a wrapped line, the button is after the last row.
        let is_end = |row: &&mut Row| !row.is_block && row.line > 0 && row.next.is_none();
        for row in rows.iter_mut().filter(is_end) {
            let Some(last) = row.parts.last() else { continue };
            let end = last.cell + length(&last.text);
            let line = row.line - 1;
            let button = plugins.iter().find_map(|(plugin, buttons)| {
                let own = placed.iter().find(|(at, own)| *at == line && own.plugin == **plugin);
                if let Some((_, Placed { button, .. })) = own {
                    let label = cut(&plain_name(&button.label), LONGEST_LABEL);
                    let (icon, command) = (button.icon, button.command.clone());
                    return Some(RowButton { cell: 0, icon, label, command });
                }
                let line = text.slice(text.line_start(line)..text.line_end(line));
                let LineButton { icon, label, command, .. } =
                    buttons.iter().find(|button| button.line.matches(&line))?;
                let (icon, command) = (Some(*icon), Some(command.clone()));
                Some(RowButton { cell: 0, icon, label: label.clone(), command })
            });
            let Some(button) = button else { continue };
            // The button covers the end of a line without room for both.
            let cell = (end + GAP).min(cells.saturating_sub(button.cells()));
            row.clear(&(cell.saturating_sub(1)..cell + button.cells()));
            row.button = Some(RowButton { cell, ..button });
        }
    }
}
