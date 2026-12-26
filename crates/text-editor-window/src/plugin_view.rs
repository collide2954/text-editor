//! The views of plugins. A view has the lines of its plugin, and in some views an input at the end.

use std::collections::HashMap;
use std::ops::Range;
use std::slice;

use text_editor_interface::text::plain_name;
use text_editor_interface::{Line, PictureId, Strip, Tone as PluginTone, View as Content, ViewId};
use text_editor_text::{Document, Text};

use crate::colors::Colors;
use crate::differences::Differences;
use crate::listing::{Piece, Tone};
use crate::picture::{Picture, PictureRow};
use crate::screen::{Row, View, cut, length};
use crate::wrapping::UNLIMITED;

/// The pictures of a plugin, by the IDs in the lines of its views.
pub type Pictures = HashMap<PictureId, Picture>;

/// A view of a plugin.
#[derive(Clone, Debug)]
pub struct PluginView {
    /// The ID of the plugin.
    pub plugin: String,
    /// The display name of the plugin.
    pub plugin_name: String,
    pub id: ViewId,
    pub name: String,
    pub kind: String,
    pub status: String,
    /// Whether something would be lost if the user closed the view.
    pub is_unfinished: bool,
    /// Whether the plugin has ended. The view is open only for the text of the user.
    pub has_ended: bool,
    /// The number of changes since the plugin opened the view.
    pub changes: u32,
    lines: Vec<Line>,
    /// The text before the input, or `None` if the view does not have one.
    prompt: Option<String>,
}

impl PluginView {
    /// Creates a view and returns it with the text for its input.
    pub fn new(plugin: &str, plugin_name: &str, content: Content) -> (Self, String) {
        let Content { id, name, kind, status, is_unfinished, lines, input } = content;
        let (prompt, input) = input.map(|input| (input.prompt, input.text)).unzip();
        let view = Self {
            plugin: plugin.to_owned(),
            plugin_name: plugin_name.to_owned(),
            id,
            name: plain_name(&name),
            kind,
            status: plain_name(&status),
            is_unfinished,
            has_ended: false,
            changes: 0,
            lines: lines.into_iter().map(clean).collect(),
            prompt: prompt.map(|prompt| plain_name(&prompt)),
        };
        (view, input.unwrap_or_default())
    }

    pub const fn has_input(&self) -> bool {
        self.prompt.is_some()
    }

    /// Returns the number of lines of the plugin.
    pub const fn height(&self) -> usize {
        self.lines.len()
    }

    /// Returns the item of a line.
    pub fn item(&self, line: usize) -> Option<u64> {
        self.lines.get(line)?.item
    }

    /// Replaces the lines of a range, and returns whether the range is valid.
    pub fn change(&mut self, range: Range<usize>, lines: Vec<Line>) -> bool {
        self.changes += 1;
        let is_valid = range.start <= range.end && range.end <= self.lines.len();
        if is_valid {
            self.lines.splice(range, lines.into_iter().map(clean));
        }
        is_valid
    }

    /// Returns the lines of the plugin as text. Each one ends with a line break if an input follows.
    pub fn text(&self) -> String {
        let mut text = self.lines.iter().map(text).collect::<Vec<_>>().join("\n");
        if self.has_input() && !self.lines.is_empty() {
            text.push('\n');
        }
        text
    }

    /// Returns the text for the mode line.
    pub fn standing(&self) -> String {
        match self.status.as_str() {
            _ if self.has_ended => format!("{}, not running", self.plugin_name),
            "" => self.plugin_name.clone(),
            status => status.to_owned(),
        }
    }

    /// Returns the width of a row of the input. The last cell of the window is free, for the cursor
    /// at the end of the row.
    pub fn input_width(&self, width: usize) -> usize {
        width.saturating_sub(self.prompt_width() + 1)
    }

    fn prompt_width(&self) -> usize {
        self.prompt.as_deref().map_or(0, length)
    }

    /// Returns the view of the text on a line, and the cell where this view starts. No line scrolls
    /// sideways. `width` is the width of the window in cells.
    pub fn view_of(&self, view: &View, line: usize, width: usize) -> (View, usize) {
        let cells = if self.has_input() { UNLIMITED } else { width };
        let start = if line < self.lines.len() { 0 } else { self.prompt_width() };
        (View { left: 0, cells, ..*view }, start)
    }

    /// Returns the rows for a range of lines. `document` has the line breaks of the wrapped input.
    pub fn rows(
        &self,
        view: &View,
        lines: Range<usize>,
        document: &Document,
        pictures: &Pictures,
        width: usize,
    ) -> Vec<Row> {
        let (colors, differences) = (Colors::default(), Differences::default());
        let row = |line: usize| {
            let (view, start) = self.view_of(view, line, width);
            let mut row = view.rows(line..line + 1, document, &colors, &[], &differences).pop()?;
            row.fringe.is_cut = [false; 2];
            let edge = width.saturating_sub(1);
            row.cursors = row.cursors.iter().map(|cell| (cell + start).min(edge)).collect();
            let moved = |cells: &Range<usize>| cells.start + start..(cells.end + start).min(width);
            // Spaces after the last word of a row can go beyond the edge of the window.
            row.selected =
                row.selected.iter().map(moved).filter(|cells| !cells.is_empty()).collect();
            if let Some(line) = self.lines.get(line) {
                row.parts.clear();
                (row.pieces, row.picture) = drawn(line, pictures, width);
            } else {
                for part in &mut row.parts {
                    part.cell += start;
                }
            }
            if let Some(prompt) = self.prompt.as_ref().filter(|_| line == self.lines.len()) {
                row.pieces.push(Piece { cell: 0, text: prompt.clone(), tone: Tone::Quiet });
            }
            Some(row)
        };
        let lines = lines.start..lines.end.min(document.text().line_count());
        lines.filter_map(row).collect()
    }

    /// Adds the matches of a search to the rows of a window of this width. `current` is the index of
    /// the match at the cursor.
    pub fn mark_found(
        &self,
        view: &View,
        rows: &mut [Row],
        text: &Text,
        matches: &[Range<usize>],
        current: Option<usize>,
        width: usize,
    ) {
        for row in rows {
            let (view, start) = self.view_of(view, row.line - 1, width);
            view.mark_found(slice::from_mut(row), text, matches, current);
            for found in &mut row.found {
                found.cells = found.cells.start + start..(found.cells.end + start).min(width);
            }
            row.found.retain(|found| !found.cells.is_empty());
        }
    }

    /// Returns a mark for a line, which finds the line again after a change.
    pub fn mark(&self, line: usize) -> LineMark {
        let mut items: Vec<_> = self.lines.iter().skip(line).filter_map(|line| line.item).collect();
        items.dedup();
        let end = items.first().and_then(|item| self.end_of(*item));
        LineMark { line, items, distance: end.map_or(0, |end| end.saturating_sub(line)) }
    }

    /// Returns the line of a mark. This is the line with the same distance from the end of its item,
    /// or of the next item that is left. Without one, it is the line with the same number.
    pub fn find(&self, mark: &LineMark) -> usize {
        let mut ends = HashMap::new();
        for (line, item) in self.lines.iter().enumerate() {
            ends.extend(item.item.map(|item| (item, line)));
        }
        let end = mark.items.iter().find_map(|item| ends.get(item));
        end.map_or(mark.line, |end| end.saturating_sub(mark.distance))
    }

    /// Returns the last line of an item.
    fn end_of(&self, item: u64) -> Option<usize> {
        self.lines.iter().rposition(|line| line.item == Some(item))
    }
}

/// A line with the items from there on.
#[derive(Clone, Debug)]
pub struct LineMark {
    line: usize,
    items: Vec<u64>,
    /// The number of lines to the last line of the first item.
    distance: usize,
}

/// Returns a line that has the same cells on the screen as in the text. A piece never starts before
/// the end of the last one.
fn clean(mut line: Line) -> Line {
    let mut end = 0;
    for piece in &mut line.pieces {
        piece.text = plain_name(&piece.text);
        piece.cell = piece.cell.max(end);
        let cells = u16::try_from(length(&piece.text)).unwrap_or(u16::MAX);
        end = piece.cell.saturating_add(cells);
    }
    line.strip = line.strip.filter(|strip| strip.width > 0 && strip.row < strip.height);
    line
}

/// Returns a row of the list above the minibuffer.
pub fn guide_row(line: Line, width: usize) -> Row {
    let (pieces, _) = drawn(&clean(line), &Pictures::new(), width);
    Row { pieces, ..Row::default() }
}

fn text(line: &Line) -> String {
    let mut text = String::new();
    let mut end = 0;
    for piece in &line.pieces {
        let cell = usize::from(piece.cell);
        text.extend(std::iter::repeat_n(' ', cell.saturating_sub(end)));
        text.push_str(&piece.text);
        end = cell.max(end) + length(&piece.text);
    }
    text
}

/// Returns the pieces of a line and its row of a picture. The pieces under the picture are left out.
fn drawn(line: &Line, pictures: &Pictures, width: usize) -> (Vec<Piece>, Option<PictureRow>) {
    let picture = line.strip.and_then(|strip| {
        let Strip { picture, cell, width, height, row } = strip;
        Some(PictureRow {
            picture: pictures.get(&picture)?.clone(),
            cell: cell.into(),
            area: [width.into(), height.into()],
            row: row.into(),
        })
    });
    let first = picture.as_ref().map_or(width, |picture| picture.cell.min(width));
    let pieces = line.pieces.iter().filter(|piece| usize::from(piece.cell) < first);
    let pieces = pieces.map(|piece| {
        let cell = usize::from(piece.cell);
        let tone = match piece.tone {
            PluginTone::Plain => Tone::Plain,
            PluginTone::Quiet => Tone::Quiet,
            PluginTone::New => Tone::New,
            PluginTone::Wrong => Tone::Danger,
        };
        Piece { cell, text: cut(&piece.text, width - cell), tone }
    });
    (pieces.collect(), picture)
}

#[cfg(test)]
mod tests {
    use text_editor_interface::{Input, Piece};

    use super::*;

    fn line(item: Option<u64>, pieces: &[(u16, &str)]) -> Line {
        let piece = |(cell, text): &(u16, &str)| Piece {
            cell: *cell,
            text: (*text).into(),
            tone: PluginTone::Plain,
        };
        Line { pieces: pieces.iter().map(piece).collect(), item, strip: None }
    }

    fn view(lines: Vec<Line>, has_input: bool) -> PluginView {
        let content = Content {
            id: ViewId(1),
            name: "a\nb".into(),
            kind: "list".into(),
            status: String::new(),
            is_unfinished: false,
            lines,
            input: has_input.then(|| Input { prompt: "> ".into(), text: String::new() }),
        };
        PluginView::new("chat", "Chat", content).0
    }

    #[test]
    fn the_text_has_the_cells_of_the_screen() {
        let lines = vec![line(None, &[(2, "a"), (6, "b\u{202e}\nc")]), line(None, &[]), {
            // The second piece starts before the end of the first one.
            line(None, &[(0, "\u{6f22}\u{5b57}"), (2, "x"), (8, "y")])
        }];
        let mut view = view(lines, false);
        assert_eq!(view.name, "a b");
        assert_eq!(view.text(), "  a   b c\n\n\u{6f22}\u{5b57}x   y");
        view.prompt = Some(String::new());
        assert!(view.text().ends_with("y\n"), "the input has its own line");
        assert_eq!(view.standing(), "Chat");
    }

    #[test]
    fn a_change_outside_the_lines_is_not_valid() {
        let mut view = view(vec![line(None, &[(0, "a")]), line(None, &[(0, "b")])], false);
        assert!(view.change(1..2, vec![line(None, &[(0, "c")]), line(None, &[(0, "d")])]));
        assert_eq!(view.text(), "a\nc\nd");
        assert!(!view.change(2..4, Vec::new()));
        #[expect(clippy::reversed_empty_ranges, reason = "a plugin can send it")]
        let is_valid = view.change(2..1, Vec::new());
        assert!(!is_valid);
        assert_eq!((view.text().as_str(), view.changes), ("a\nc\nd", 3));
    }

    #[test]
    fn a_line_is_found_by_its_item() {
        let lines = |items: &[Option<u64>]| items.iter().map(|item| line(*item, &[])).collect();
        let old = [None, Some(1), Some(1), None, Some(2), Some(3), Some(3)];
        let mut view = view(lines(&old), true);
        let marks: Vec<_> = (0..8).map(|line| view.mark(line)).collect();
        let found =
            |view: &PluginView| marks.iter().map(|mark| view.find(mark)).collect::<Vec<_>>();
        assert_eq!(found(&view), [0, 1, 2, 3, 4, 5, 6, 7]);
        // Two lines before the first item, and one more for item 1.
        view.change(0..1, lines(&[Some(8), None, None, Some(1)]));
        assert_eq!(found(&view), [3, 4, 5, 6, 7, 8, 9, 7]);
        // Without item 2, the next one takes its place.
        view.change(7..8, Vec::new());
        assert_eq!(found(&view)[4], 8);
    }

    #[test]
    fn a_picture_hides_the_pieces_below_it() {
        let strip = Strip { picture: PictureId(7), cell: 8, width: 4, height: 2, row: 1 };
        let line = Line { strip: Some(strip), ..line(None, &[(0, "Anna"), (8, "[Picture]")]) };
        let mut pictures = Pictures::new();
        let texts = |(pieces, _): &(Vec<crate::listing::Piece>, _)| {
            pieces.iter().map(|piece| piece.text.clone()).collect::<Vec<_>>()
        };
        let before = drawn(&line, &pictures, 12);
        assert_eq!(texts(&before), ["Anna", "[Pi\u{2026}"]);
        assert!(before.1.is_none());
        pictures.insert(PictureId(7), Picture::new(1, 1, vec![0; 4]).unwrap());
        let after = drawn(&line, &pictures, 12);
        assert_eq!(texts(&after), ["Anna"]);
        let row = after.1.unwrap();
        assert_eq!((row.cell, row.area, row.row), (8, [4, 2], 1));
        let outside = Strip { row: 2, ..strip };
        assert_eq!(clean(Line { strip: Some(outside), ..line }).strip, None);
    }
}
