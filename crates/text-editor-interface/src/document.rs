//! The open files that a plugin follows, and the blocks and the buttons that it adds to their lines.
//!
//! A document is an open file with an extension that the manifest of the plugin names. All positions
//! count the characters of its text, as `char` in Rust.

use serde::{Deserialize, Serialize};

use crate::{FromPlugin, Line};

/// The ID of a document, which the editor chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DocumentId(pub u64);

/// The ID of a block, which the plugin chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BlockId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    pub id: DocumentId,
    pub path: String,
    pub text: String,
    /// Whether the file on the disk has the same text.
    pub is_saved: bool,
}

/// An event about the documents. Each plugin gets the events of one document in their order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DocumentEvent {
    /// The plugin follows a document. This replaces a document with the same ID, its text and all of
    /// its blocks.
    Opened(Document),
    /// The text has changed. The ranges are in ascending order, and have the positions before the
    /// change.
    Changed { document: DocumentId, edits: Vec<TextEdit> },
    /// Whether the file on the disk has the same text now, after a save, an edit or an undo.
    Saved { document: DocumentId, is_saved: bool },
    /// The file has closed. Its blocks are gone.
    Closed { document: DocumentId },
    /// The window shows this document now, or something else. A line of a block has `width` cells.
    Shown { document: Option<DocumentId>, width: u16 },
}

/// The replacement of a range of the text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEdit {
    pub start: u32,
    pub end: u32,
    pub text: String,
}

/// Returns the text of a document after the edits of one [`DocumentEvent::Changed`].
pub fn edited(text: &str, edits: &[TextEdit]) -> String {
    let count = |count: u32| usize::try_from(count).unwrap_or(usize::MAX);
    let mut new = String::with_capacity(text.len());
    let (mut rest, mut at) = (text.chars(), 0);
    for TextEdit { start, end, text } in edits {
        new.extend(rest.by_ref().take(count(start.saturating_sub(at))));
        new.push_str(text);
        rest.by_ref().take(count(end.saturating_sub(*start))).for_each(drop);
        at = *end;
    }
    new + rest.as_str()
}

/// The place of the cursor in a document when the user runs a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentPlace {
    pub document: DocumentId,
    pub position: u32,
}

/// Lines of a plugin below a line of a document, such as the output of a program. They are not a part
/// of the text, and move with their line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    pub id: BlockId,
    /// A position in the line above the block.
    pub position: u32,
    /// The lines, or `None` if the editor has them already from a block with the same ID.
    pub lines: Option<Vec<Line>>,
    /// Whether the lines are out of date. They are then drawn in pale colors.
    pub is_old: bool,
    /// Whether the editor shows only the number of the lines.
    pub is_folded: bool,
}

/// The blocks of a document in the editor. A plugin builds all blocks after each change, and this
/// leaves out the lines that the editor has already.
#[derive(Clone, Debug, Default)]
pub struct BlockMirror {
    blocks: Vec<Block>,
    changes: u32,
}

impl BlockMirror {
    /// Returns the message for a new list of blocks, or `None` if nothing differs. `changes` is the
    /// number of changes of the text that the plugin has received.
    pub fn update(
        &mut self,
        document: DocumentId,
        changes: u32,
        new: Vec<Block>,
    ) -> Option<FromPlugin> {
        let has_moved = self.changes != changes && !new.is_empty();
        if self.blocks == new && !has_moved {
            return None;
        }
        let old = std::mem::replace(&mut self.blocks, new);
        self.changes = changes;
        let blocks = self.blocks.iter().map(|block| {
            let same = old.iter().find(|old| old.id == block.id && old.lines == block.lines);
            let lines = if same.is_some() { None } else { block.lines.clone() };
            Block { lines, ..*block }
        });
        Some(FromPlugin::Blocks { document, changes, blocks: blocks.collect() })
    }
}

/// A button after the end of a line of a document, such as the one that stops a cell. It takes the
/// place of the button that the manifest has for this line, and it moves with the line. A click moves
/// the cursor to the end of the line, and then runs the command there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Button {
    /// A position in the line.
    pub position: u32,
    /// The name of a command in the manifest of the plugin with `files = true`. Without one, the label
    /// is only a state, such as `Waiting`.
    pub command: Option<String>,
    /// One or two short words. The editor cuts a longer label.
    pub label: String,
    pub icon: Option<ButtonIcon>,
}

/// The icon before the label of a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ButtonIcon {
    Start,
    Stop,
}

/// The buttons of a document in the editor. A plugin builds all of its buttons after each change.
#[derive(Clone, Debug, Default)]
pub struct ButtonMirror {
    buttons: Vec<Button>,
    changes: u32,
}

impl ButtonMirror {
    /// Returns the message for a new list of buttons, or `None` if nothing differs. `changes` is the
    /// number of changes of the text that the plugin has received.
    pub fn update(
        &mut self,
        document: DocumentId,
        changes: u32,
        new: Vec<Button>,
    ) -> Option<FromPlugin> {
        // The editor has moved the buttons with each change, perhaps to another line.
        let has_moved = self.changes != changes && !new.is_empty();
        if self.buttons == new && !has_moved {
            return None;
        }
        self.buttons.clone_from(&new);
        self.changes = changes;
        Some(FromPlugin::Buttons { document, changes, buttons: new })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(id: u64, position: u32, count: usize) -> Block {
        let lines = Some(vec![Line::default(); count]);
        Block { id: BlockId(id), position, lines, is_old: false, is_folded: false }
    }

    #[test]
    fn the_edits_of_a_change_have_the_positions_before_it() {
        let edit = |start, end, text: &str| TextEdit { start, end, text: text.into() };
        let edits = [edit(0, 0, "\u{e9}"), edit(1, 3, ""), edit(4, 5, "xyz")];
        assert_eq!(edited("\u{e9}bcde", &edits), "\u{e9}\u{e9}dxyz");
        assert_eq!(edited("ab", &[edit(2, 2, "c")]), "abc");
        assert_eq!(edited("ab", &[]), "ab");
    }

    #[test]
    fn only_new_lines_are_sent() {
        let mut mirror = BlockMirror::default();
        let mut update = |changes, blocks: &[Block]| {
            mirror.update(DocumentId(1), changes, blocks.to_vec()).map(|message| match message {
                FromPlugin::Blocks { document: DocumentId(1), changes: own, blocks } => {
                    assert_eq!(own, changes);
                    blocks
                }
                message => panic!("{message:?}"),
            })
        };
        assert_eq!(update(0, &[]), None);
        assert_eq!(update(1, &[]), None);
        let [one, two] = [block(1, 4, 2), block(2, 9, 1)];
        assert_eq!(update(1, &[one.clone(), two.clone()]), Some(vec![one.clone(), two.clone()]));
        assert_eq!(update(1, &[one.clone(), two.clone()]), None);
        // The editor has moved the blocks itself, and it could have moved one to another line.
        let known = |block: &Block| Block { lines: None, ..block.clone() };
        assert_eq!(update(2, &[one.clone(), two.clone()]), Some(vec![known(&one), known(&two)]));
        let old = Block { is_old: true, ..one };
        let longer = block(2, 9, 3);
        assert_eq!(update(2, &[old.clone(), longer.clone()]), Some(vec![known(&old), longer]));
        assert_eq!(update(2, &[]), Some(Vec::new()));
    }

    #[test]
    fn buttons_are_sent_again_after_a_change_of_the_text() {
        let mut mirror = ButtonMirror::default();
        let button = |label: &str| Button {
            position: 4,
            command: Some("notes-stop".into()),
            label: label.into(),
            icon: Some(ButtonIcon::Stop),
        };
        let mut is_sent = |changes, buttons: Vec<Button>| {
            let message = mirror.update(DocumentId(1), changes, buttons.clone());
            let expected = FromPlugin::Buttons { document: DocumentId(1), changes, buttons };
            message.is_some_and(|message| message == expected)
        };
        assert!(!is_sent(0, Vec::new()));
        assert!(!is_sent(1, Vec::new()));
        assert!(is_sent(1, vec![button("Halt")]));
        assert!(!is_sent(1, vec![button("Halt")]));
        assert!(is_sent(1, vec![button("Stop")]));
        assert!(is_sent(2, vec![button("Stop")]));
        assert!(is_sent(2, Vec::new()));
    }
}
