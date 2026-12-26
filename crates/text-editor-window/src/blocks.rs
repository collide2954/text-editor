//! The blocks of plugins below the lines of a file. They are not a part of the text.

use text_editor_interface::{Block, BlockId, Line};
use text_editor_text::{Change, Side, Text};

use crate::listing::{Piece, Tone};
use crate::plugin_view::{AllPictures, clean, fill};
use crate::screen::Row;

/// The blocks of a file, in the order of the text.
#[derive(Clone, Debug, Default)]
pub struct Blocks(Vec<Placed>);

#[derive(Clone, Debug)]
struct Placed {
    /// The ID of the plugin.
    plugin: String,
    id: BlockId,
    /// A position in the line above the block.
    position: usize,
    lines: Vec<Line>,
    is_old: bool,
    is_folded: bool,
}

impl Placed {
    /// Returns the number of rows, which is 1 for the lines of a folded block.
    const fn height(&self) -> usize {
        let count = self.lines.len();
        if self.is_folded && count > 1 { 1 } else { count }
    }

    fn row(&self, row: usize, cells: usize, pictures: &AllPictures) -> Option<Row> {
        let mut drawn = Row { is_block: true, ..Row::default() };
        if self.is_folded {
            let count = self.lines.len();
            let lines = if count == 1 { "line" } else { "lines" };
            let text = format!("Folded, {count} {lines}");
            drawn.pieces = vec![Piece { cell: 0, text, tone: Tone::Quiet }];
        } else {
            let pictures = pictures.get(&self.plugin);
            fill(&mut drawn, self.lines.get(row)?, &[], pictures, &(0..cells), self.is_old);
        }
        Some(drawn)
    }
}

impl Blocks {
    /// Replaces the blocks of a plugin, each with its position in the present text. A block without
    /// lines keeps those that it had.
    pub fn receive(&mut self, plugin: &str, blocks: Vec<(usize, Block)>) {
        let (mut old, others): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.0).into_iter().partition(|placed| placed.plugin == plugin);
        self.0 = others;
        for (position, Block { id, lines, is_old, is_folded, .. }) in blocks {
            let lines = lines.map(|lines| lines.into_iter().map(clean).collect());
            let lines = lines.or_else(|| {
                let known = old.iter_mut().find(|placed| placed.id == id)?;
                Some(std::mem::take(&mut known.lines))
            });
            let Some(lines) = lines else { continue };
            let plugin = plugin.to_owned();
            self.0.push(Placed { plugin, id, position, lines, is_old, is_folded });
        }
        self.0.sort_by_key(|placed| placed.position);
    }

    /// Removes the blocks of a plugin.
    pub fn remove(&mut self, plugin: &str) {
        self.0.retain(|placed| placed.plugin != plugin);
    }

    /// Moves the blocks with a change of the text.
    pub fn follow(&mut self, change: &Change) {
        for placed in &mut self.0 {
            placed.position = change.map(placed.position, Side::After);
        }
    }

    /// Returns the position of a block.
    pub fn position(&self, plugin: &str, id: BlockId) -> Option<usize> {
        let mut own = self.0.iter().filter(|placed| placed.plugin == plugin);
        own.find(|placed| placed.id == id).map(|placed| placed.position)
    }

    /// Returns a row of the blocks below a line. The first row has the index 0.
    pub fn row(
        &self,
        text: &Text,
        line: usize,
        mut row: usize,
        cells: usize,
        pictures: &AllPictures,
    ) -> Option<Row> {
        for placed in self.0.iter().filter(|placed| text.place(placed.position).line == line) {
            if row < placed.height() {
                return Some(Row { line: line + 1, ..placed.row(row, cells, pictures)? });
            }
            row -= placed.height();
        }
        None
    }

    /// Returns the number of rows below each line with a block, in the order of the lines.
    pub fn heights(&self, text: &Text) -> Vec<(usize, usize)> {
        let mut heights: Vec<(usize, usize)> = Vec::new();
        for placed in &self.0 {
            let line = text.place(placed.position).line;
            match heights.last_mut().filter(|(last, _)| *last == line) {
                Some((_, height)) => *height += placed.height(),
                None => heights.push((line, placed.height())),
            }
        }
        heights
    }
}
