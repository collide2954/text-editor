//! The message of the next commit.

use text_editor_protocol::{CommitContent, Kind};

use crate::screen::{Part, Row, View, length};

/// The width of a title that the lists of other programs show without a cut.
const TITLE: usize = 72;

/// The `*commit*` buffer. Its text is the message.
#[derive(Clone, Debug)]
pub struct Message {
    pub folder: String,
    pub branch: Option<String>,
    pub content: CommitContent,
    /// The number of the changes in the pane below. Git commits only these.
    pub id: u64,
    /// Whether Git is making the commit now.
    pub is_sent: bool,
    /// Whether the user has closed the pane with the diff.
    pub hides_diff: bool,
}

/// Returns the title of the changes below the message.
pub const fn title(content: CommitContent) -> &'static str {
    match content {
        CommitContent::Staged => "Staged changes",
        CommitContent::Tracked => "All changes in tracked files",
        CommitContent::Amended => "The last commit with the staged changes",
    }
}

impl Message {
    pub const fn title(&self) -> &'static str {
        title(self.content)
    }
}

/// Draws the part of the first line after 72 cells in the color of comments.
pub fn mark_long_title(rows: &mut [Row], view: &View) {
    let Some(row) = rows.iter_mut().find(|row| row.line == 1) else { return };
    let limit = TITLE.saturating_sub(view.left);
    let parts = std::mem::take(&mut row.parts);
    for part in parts {
        let mut own = String::new();
        let mut rest = String::new();
        for character in part.text.chars() {
            let is_over =
                part.cell + length(&own) + length(character.encode_utf8(&mut [0; 4])) > limit;
            if is_over || !rest.is_empty() { &mut rest } else { &mut own }.push(character);
        }
        let cell = part.cell + length(&own);
        if !own.is_empty() {
            row.parts.push(Part { text: own, ..part });
        }
        if !rest.is_empty() {
            row.parts.push(Part { cell, text: rest, kind: Some(Kind::Comment) });
        }
    }
}
