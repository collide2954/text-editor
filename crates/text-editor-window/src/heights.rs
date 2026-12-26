//! The rows of a document. A wrapped line has several rows, and the blocks of plugins have rows below
//! their line.

use text_editor_text::{Change, Text};

use crate::wrapping::{Rows, Wrap};

/// The place of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// The row with this index in the text of a line.
    Text { line: usize, row: usize },
    /// The row with this index in the blocks below a line.
    Block { line: usize, row: usize },
}

impl Spot {
    pub const fn line(self) -> usize {
        let (Self::Text { line, .. } | Self::Block { line, .. }) = self;
        line
    }
}

/// The number of rows of each line and of the blocks below it. The rows of both are counted together,
/// from 0 at the first line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Heights {
    /// The rows of the text without the blocks.
    pub text: Rows,
    /// The number of rows below the lines with a block, in the order of the lines.
    pub blocks: Vec<(usize, usize)>,
}

impl Heights {
    /// Returns the first row of a line. For the number of lines, this is the number of all rows.
    pub fn row(&self, line: usize) -> usize {
        let above = self.blocks.iter().take_while(|(place, _)| *place < line);
        self.text.row(line) + above.map(|(_, height)| height).sum::<usize>()
    }

    pub fn spot(&self, row: usize) -> Spot {
        let mut above = 0;
        for &(line, height) in &self.blocks {
            let end = self.text.row(line + 1) + above;
            if row < end {
                break;
            }
            if row < end + height {
                return Spot::Block { line, row: row - end };
            }
            above += height;
        }
        let (line, row) = self.text.line(row - above);
        Spot::Text { line, row }
    }

    /// Returns the number of rows of a line and of the blocks below it.
    pub fn height(&self, line: usize) -> usize {
        self.row(line + 1) - self.row(line)
    }

    /// Wraps the lines by another rule.
    pub fn wrap(&mut self, wrap: Option<Wrap>, text: &Text) {
        self.text = Rows::new(wrap, text);
    }

    /// Updates the rows of the text after a change from `old` to `new`.
    pub fn follow(&mut self, change: &Change, old: &Text, new: &Text) {
        self.text.follow(change, old, new);
    }
}
