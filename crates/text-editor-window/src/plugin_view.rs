//! The views of plugins. A view has the lines of its plugin, and in some views an input at the end.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::slice;

use text_editor_interface::text::plain_name;
use text_editor_interface::{Line, PictureId, Strip, Tone as PluginTone, View as Content, ViewId};
use text_editor_text::{Document, Text};

use crate::colors::Colors;
use crate::differences::Differences;
use crate::listing::{Piece, Tone};
use crate::picture::{Gap, PictureRow, Shades};
use crate::screen::{Row, View, cut, joined, length, visible};
use crate::wrapping::{UNLIMITED, Wrap};

/// The pictures of a plugin, by the IDs in its lines.
pub type Pictures = HashMap<PictureId, Shades>;
/// The pictures of each plugin, by its ID.
pub type AllPictures = BTreeMap<String, Pictures>;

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
    /// The pictures beside those in the lines, by the number of the line.
    beside: HashMap<usize, Vec<Strip>>,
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
            beside: HashMap::new(),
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
        self.beside.clear();
        is_valid
    }

    /// Replaces the pictures beside those in the lines.
    pub fn set_beside(&mut self, strips: Vec<(u32, Strip)>) {
        self.beside.clear();
        for (line, strip) in strips.into_iter().filter(|(_, strip)| is_valid(strip)) {
            let line = usize::try_from(line).unwrap_or(usize::MAX);
            self.beside.entry(line).or_default().push(strip);
        }
    }

    fn beside(&self, line: usize) -> &[Strip] {
        self.beside.get(&line).map_or(&[], Vec::as_slice)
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

    /// Returns the rule by which the input is wrapped in a window of this width.
    pub fn wrap(&self, width: usize) -> Wrap {
        Wrap { first: self.height(), ..Wrap::words(width.saturating_sub(self.prompt_width())) }
    }

    fn prompt_width(&self) -> usize {
        self.prompt.as_deref().map_or(0, length)
    }

    /// Returns the view of the text on a line, and the cell where this view starts. No line scrolls
    /// sideways. `width` is the width of the window in cells.
    pub fn view_of(&self, view: &View, line: usize, width: usize) -> (View, usize) {
        let cells = if self.has_input() { UNLIMITED } else { width };
        let start = if line < self.lines.len() { 0 } else { self.prompt_width() };
        (view.sized(0, cells), start)
    }

    /// Returns the rows in a range.
    pub fn rows(
        &self,
        view: &View,
        shown: Range<usize>,
        document: &Document,
        pictures: Option<&Pictures>,
        width: usize,
    ) -> Vec<Row> {
        let (colors, differences) = (Colors::default(), Differences::default());
        let row = |row: usize| {
            let line = view.line_of(row);
            let (view, start) = self.view_of(view, line, width);
            let mut row = view.rows(row..row + 1, document, &colors, &[], &differences).pop()?;
            row.fringe.is_cut = [false; 2];
            let edge = width.saturating_sub(1);
            row.cursors = row.cursors.iter().map(|cell| (cell + start).min(edge)).collect();
            let moved = |cells: &Range<usize>| cells.start + start..(cells.end + start).min(width);
            // Spaces after the last word of a row can go beyond the edge of the window.
            row.selected =
                row.selected.iter().map(moved).filter(|cells| !cells.is_empty()).collect();
            if let Some(own) = self.lines.get(line) {
                row.parts.clear();
                draw(&mut row, own, self.beside(line), pictures, false, |cell, text| {
                    (cell < width).then(|| (cell, cut(text, width - cell)))
                });
            } else {
                for part in &mut row.parts {
                    part.cell += start;
                }
                for swatch in &mut row.swatches {
                    swatch.cells = moved(&swatch.cells);
                }
            }
            let is_first = line == self.lines.len() && row.start == 0;
            if let Some(prompt) = self.prompt.as_ref().filter(|_| is_first) {
                row.pieces.push(Piece { cell: 0, text: prompt.clone(), tone: Tone::Quiet });
            }
            Some(row)
        };
        shown.filter_map(row).collect()
    }

    /// Writes the visible cells of the lines into the rows with their text.
    pub fn fill_rows(&self, rows: &mut [Row], cells: &Range<usize>, pictures: Option<&Pictures>) {
        for row in rows {
            let line = row.line - 1;
            if let Some(own) = self.lines.get(line) {
                row.parts.clear();
                fill(row, own, self.beside(line), pictures, cells, false);
            }
        }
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
        let is_inside = self.item(line).is_some();
        LineMark { line, items, is_inside, distance: end.map_or(0, |end| end.saturating_sub(line)) }
    }

    /// Returns the line of a mark. This is the line with the same distance from the end of its item,
    /// or of the next item that is left. A line of an item stays in it, also if the item is shorter
    /// now. Without an item, it is the line with the same number.
    pub fn find(&self, mark: &LineMark) -> usize {
        let mut places = HashMap::<u64, (usize, usize)>::new();
        for (line, item) in self.lines.iter().enumerate() {
            if let Some(item) = item.item {
                places.entry(item).or_insert((line, line)).1 = line;
            }
        }
        let place = mark.items.iter().find_map(|item| places.get(item));
        place.map_or(mark.line, |(first, last)| {
            let line = last.saturating_sub(mark.distance);
            if mark.is_inside { line.max(*first) } else { line }
        })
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
    /// Whether the line belongs to the first item.
    is_inside: bool,
    /// The number of lines to the last line of the first item.
    distance: usize,
}

/// Returns a line that has the same cells on the screen as in the text. A piece never starts before
/// the end of the last one.
pub fn clean(mut line: Line) -> Line {
    let mut end = 0;
    for piece in &mut line.pieces {
        piece.text = plain_name(&piece.text);
        piece.cell = piece.cell.max(end);
        let cells = u16::try_from(length(&piece.text)).unwrap_or(u16::MAX);
        end = piece.cell.saturating_add(cells);
    }
    line.strip = line.strip.filter(is_valid);
    line
}

/// Returns a row of the list above the minibuffer.
pub fn guide_row(line: Line, width: usize) -> Row {
    let mut row = Row::default();
    fill(&mut row, &clean(line), &[], None, &(0..width), false);
    row
}

const fn is_valid(strip: &Strip) -> bool {
    strip.width > 0 && strip.row < strip.height
}

const fn tone(tone: PluginTone) -> Tone {
    match tone {
        PluginTone::Plain => Tone::Plain,
        PluginTone::Quiet => Tone::Quiet,
        PluginTone::New => Tone::New,
        PluginTone::Wrong => Tone::Danger,
        PluginTone::Head => Tone::Head,
        PluginTone::Differs => Tone::Differs,
        PluginTone::Pending => Tone::Pending,
    }
}

fn pieces(line: &Line) -> impl Iterator<Item = Piece> {
    line.pieces.iter().map(|piece| Piece {
        cell: piece.cell.into(),
        text: piece.text.clone(),
        tone: tone(piece.tone),
    })
}

fn text(line: &Line) -> String {
    joined(&pieces(line).collect::<Vec<_>>())
}

/// Writes the pieces and the pictures of a line into a row. A picture hides the pieces that start in
/// its cells, and the row also gets the area of a picture that is still loading. `shown` returns the
/// visible part of a piece and its cell in the row.
fn draw(
    row: &mut Row,
    line: &Line,
    beside: &[Strip],
    pictures: Option<&Pictures>,
    is_old: bool,
    shown: impl Fn(usize, &str) -> Option<(usize, String)>,
) {
    let picture = |strip: &Strip| {
        Some(PictureRow {
            picture: pictures?.get(&strip.picture)?.get(is_old).clone(),
            cell: strip.cell.into(),
            area: [strip.width.into(), strip.height.into()],
            row: strip.row.into(),
        })
    };
    let strips = || line.strip.iter().chain(beside);
    row.pictures = strips().filter_map(picture).collect();
    let is_missing = |strip: &&Strip| pictures.is_none_or(|own| !own.contains_key(&strip.picture));
    let gap = |strip: &Strip| Gap {
        cell: strip.cell.into(),
        width: strip.width.into(),
        ends: [strip.row == 0, strip.row + 1 == strip.height],
    };
    row.gaps = strips().filter(is_missing).map(gap).collect();
    let is_hidden = |cell: usize| {
        let covers = |own: &PictureRow| (own.cell..own.cell + own.area[0]).contains(&cell);
        row.pictures.iter().any(covers)
    };
    let pieces = pieces(line).filter(|piece| !is_hidden(piece.cell)).filter_map(|piece| {
        let (cell, text) = shown(piece.cell, &piece.text)?;
        Some(Piece { cell, text, tone: if is_old { Tone::Quiet } else { piece.tone } })
    });
    row.show_pieces(pieces.collect());
}

/// Writes the visible cells of a line into a row, and marks a line that is cut off. A picture does not
/// move sideways, because the text beside it is part of the picture.
pub fn fill(
    row: &mut Row,
    line: &Line,
    beside: &[Strip],
    pictures: Option<&Pictures>,
    cells: &Range<usize>,
    is_old: bool,
) {
    draw(row, line, beside, pictures, is_old, |cell, text| {
        let own = cells.start.saturating_sub(cell)..cells.end.saturating_sub(cell);
        let (first, text) = visible(text, &own)?;
        Some((cell.max(cells.start) - cells.start + first, text))
    });
    let end = line.pieces.last().map_or(0, |last| usize::from(last.cell) + length(&last.text));
    row.fringe.is_cut = [cells.start > 0 && end > 0, end > cells.end];
}

#[cfg(test)]
mod tests {
    use text_editor_interface::{Input, Piece};

    use super::*;
    use crate::picture::Picture;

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
    fn a_line_stays_in_an_item_that_gets_shorter() {
        let lines = |items: &[u64]| items.iter().map(|item| line(Some(*item), &[])).collect();
        let mut view = view(lines(&[1, 2, 2, 2, 2]), false);
        let marks = [1, 2, 4].map(|line| view.mark(line));
        view.change(2..5, lines(&[2]));
        assert_eq!(marks.map(|mark| view.find(&mark)), [1, 1, 2]);
    }

    #[test]
    fn a_picture_hides_the_pieces_below_it() {
        let strip = Strip { picture: PictureId(7), cell: 8, width: 4, height: 2, row: 1 };
        let line = Line { strip: Some(strip), ..line(None, &[(0, "Anna"), (8, "[Picture]")]) };
        let mut pictures = Pictures::new();
        let filled = |pictures: &Pictures, is_old| {
            let mut row = Row::default();
            fill(&mut row, &line, &[], Some(pictures), &(0..12), is_old);
            let texts: Vec<_> = row.pieces.iter().map(|piece| piece.text.clone()).collect();
            (texts, row.pictures, row.gaps)
        };
        // The area does not change its size when the picture arrives.
        let gap = Gap { cell: 8, width: 4, ends: [false, true] };
        let texts = vec!["Anna".into(), "[Pic".into()];
        assert_eq!(filled(&pictures, false), (texts, Vec::new(), vec![gap]));
        let picture = Picture::new(1, 1, vec![9; 4]).unwrap();
        pictures.insert(PictureId(7), Shades::new(picture.clone()));
        let (texts, rows, gaps) = filled(&pictures, false);
        assert_eq!((texts, gaps), (vec!["Anna".into()], Vec::new()));
        assert_eq!(rows, [PictureRow { picture, cell: 8, area: [4, 2], row: 1 }]);
        let (_, old, _) = filled(&pictures, true);
        assert_eq!(old[0].picture.pixels()[..], [9, 9, 9, 3]);
        let outside = Strip { row: 2, ..strip };
        assert_eq!(clean(Line { strip: Some(outside), ..line }).strip, None);
    }
}
