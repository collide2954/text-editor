//! Parts of a document, and the pieces that a copy takes from them.

use std::ops::{Range, RangeInclusive};

use unicode_segmentation::UnicodeSegmentation;

use crate::{Change, Document, Edit, Extent, Reach, Selection, Selections, Side, Text};

/// A part of a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Area {
    Characters(Range<usize>),
    /// Whole lines.
    Lines(RangeInclusive<usize>),
    /// The same columns in several lines, with one range for each line.
    Block(Vec<Range<usize>>),
}

impl Area {
    pub fn lines(text: &Text, first: usize, last: usize) -> Self {
        let end = text.last_line();
        Self::Lines(first.min(end)..=last.min(end))
    }

    /// Returns the area of the columns between two positions. With `to_ends`, it includes each line
    /// up to its end. An emoji of several characters has one column.
    pub fn block(text: &Text, one: usize, other: usize, to_ends: bool) -> Self {
        let (top, bottom) = (text.place(one.min(other)).line, text.place(one.max(other)).line);
        let (one, other) = (text.cluster(one), text.cluster(other));
        let (left, right) = (one.min(other), one.max(other) + 1);
        let ranges = (top..=bottom).map(|line| {
            let end = || text.cluster_start(line, right);
            text.cluster_start(line, left)..if to_ends { text.line_end(line) } else { end() }
        });
        Self::Block(ranges.collect())
    }

    /// Returns the area between a position and the target of a movement. A target at the start of a
    /// line leaves this line out, and then whole lines count if nothing is before the first position.
    pub fn between(text: &Text, from: usize, reach: Reach) -> Self {
        let (start, end) = (from.min(reach.head), from.max(reach.head));
        let (first, last) = (text.place(start).line, text.place(end).line);
        match reach.extent {
            Extent::Lines => Self::lines(text, first, last),
            Extent::Through => {
                let is_at_end = end >= text.line_end(last);
                Self::Characters(start..if is_at_end { end } else { text.next_character(end) })
            }
            Extent::Before if last > first && end == text.line_start(last) => {
                if start <= text.first_letter(first) {
                    Self::lines(text, first, last - 1)
                } else {
                    Self::Characters(start..text.line_end(last - 1))
                }
            }
            Extent::Before => Self::Characters(start..end),
        }
    }

    /// Returns whole lines in place of an area of several lines with only spaces around it.
    #[must_use]
    pub fn widened(self, text: &Text) -> Self {
        let Self::Characters(Range { start, end }) = self else { return self };
        let (first, last) = (text.place(start).line, text.place(end).line);
        let is_alone = first < last
            && start <= text.first_letter(first)
            && text.slice(end..text.line_end(last)).trim().is_empty();
        if is_alone { Self::lines(text, first, last) } else { self }
    }

    /// Returns the first and the last line. A line of which only the start is a border does not
    /// count.
    pub fn first_and_last_line(&self, text: &Text) -> (usize, usize) {
        match self {
            Self::Lines(lines) => (*lines.start(), *lines.end()),
            Self::Block(ranges) => {
                let line = |range: Option<&Range<usize>>| {
                    text.place(range.map_or(0, |range| range.start)).line
                };
                (line(ranges.first()), line(ranges.last()))
            }
            Self::Characters(Range { start, end }) => {
                let (start, end) = (*start, *end);
                let last = if end > start { text.previous_character(end) } else { end };
                (text.place(start).line, text.place(last).line)
            }
        }
    }

    /// Returns the ranges of the content. Lines do not include their last line break.
    pub fn ranges(&self, text: &Text) -> Vec<Range<usize>> {
        match self {
            Self::Characters(range) => vec![range.clone()],
            Self::Lines(lines) => {
                let (start, end) = (text.line_start(*lines.start()), text.line_end(*lines.end()));
                vec![Range { start, end }]
            }
            Self::Block(ranges) => ranges.clone(),
        }
    }

    /// Returns the range from the start of the content to its end.
    pub fn range(&self, text: &Text) -> Range<usize> {
        let ranges = self.ranges(text);
        let start = ranges.first().map_or(0, |range| range.start);
        start..ranges.last().map_or(start, |range| range.end)
    }

    /// Returns the ranges that a deletion removes. Whole lines take a line break with them.
    fn removed(&self, text: &Text) -> Vec<Range<usize>> {
        let Self::Lines(lines) = self else { return self.ranges(text) };
        let (first, last) = (*lines.start(), *lines.end());
        let (start, end) = (text.line_start(first), text.line_end(last));
        vec![match first.checked_sub(1) {
            _ if end < text.len() => start..end + 1,
            Some(above) => text.line_end(above)..end,
            None => start..end,
        }]
    }
}

/// The form of a piece, which decides where it goes when it is put back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Characters,
    Lines,
    Block,
}

/// The text of an area.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Piece {
    /// The text. Lines end with a line break, and those of a block are separated by one.
    pub text: String,
    pub shape: Shape,
}

impl Piece {
    /// Creates the piece for text of an unknown shape. Text that ends with a line break is lines.
    pub fn new(text: String) -> Self {
        let shape = if text.ends_with('\n') { Shape::Lines } else { Shape::Characters };
        Self { text, shape }
    }

    /// Returns the text of the areas. Several areas become the lines of a block.
    pub fn of(text: &Text, areas: &[Area]) -> Self {
        let parts = areas.iter().flat_map(|area| area.ranges(text));
        let parts: Vec<_> = parts.map(|range| text.slice(range)).collect();
        let is_lines = |area: &Area| matches!(area, Area::Lines(_));
        let shape = match areas {
            [Area::Characters(_)] => Shape::Characters,
            _ if areas.iter().all(is_lines) => Shape::Lines,
            _ => Shape::Block,
        };
        let end = if shape == Shape::Lines { "\n" } else { "" };
        Self { text: parts.join("\n") + end, shape }
    }

    /// Changes the rows of a block to lines.
    #[must_use]
    pub fn into_lines(self) -> Self {
        if self.shape != Shape::Block {
            return self;
        }
        Self { text: self.text + "\n", shape: Shape::Lines }
    }

    /// Returns the maximum number of bytes that the piece adds beside a column, if it is repeated. The
    /// rows of a block get the same width, and start at the same column.
    pub fn size(&self, times: usize, column: usize) -> usize {
        if self.shape != Shape::Block {
            return self.text.len().saturating_mul(times);
        }
        let widest = self.text.split('\n').map(str::len).max().unwrap_or(0);
        let row = widest.saturating_mul(times).saturating_add(column + 1);
        row.saturating_mul(self.text.split('\n').count())
    }

    /// Adds another piece at the end. Characters after lines become a line.
    pub fn add(&mut self, other: &Self) {
        if self.shape == Shape::Characters && other.shape != Shape::Characters
            || self.shape == Shape::Block
        {
            self.text.push('\n');
        }
        self.text.push_str(&other.text);
        if (self.shape, other.shape) != (Shape::Characters, Shape::Characters) {
            self.shape = if self.shape == Shape::Block { Shape::Block } else { Shape::Lines };
        }
        if self.shape == Shape::Lines && !self.text.ends_with('\n') {
            self.text.push('\n');
        }
    }
}

/// The place of a cursor after a change.
#[derive(Clone, Copy, Debug)]
enum Goal {
    At(usize),
    /// The first letter of the line at a position.
    Line(usize),
}

impl Goal {
    fn cursor(self, text: &Text) -> Selection {
        Selection::cursor(match self {
            Self::At(position) => text.character_start(position.min(text.len())),
            Self::Line(position) => {
                text.first_letter(text.place(position).line.min(text.last_line()))
            }
        })
    }
}

impl Document {
    /// Deletes the areas. Each cursor goes to the start of its area, or to the text of the line that
    /// takes the place of deleted lines.
    pub fn delete_areas(&mut self, areas: &[Area]) -> Change {
        let text = self.text();
        let edits = areas.iter().flat_map(|area| area.removed(text));
        let edits = edits.map(|range| Edit::new(range, "")).collect();
        self.edit_areas(areas, edits)
    }

    /// Replaces each grapheme cluster of the areas, but no line break. Each cursor goes to the start of
    /// its area.
    pub fn map_areas(&mut self, areas: &[Area], map: impl Fn(&str) -> String) -> Change {
        let text = self.text();
        let edits = areas.iter().flat_map(|area| area.ranges(text)).map(|range| {
            let old = text.slice(range.clone());
            let new =
                old.graphemes(true).map(|own| if own == "\n" { own.into() } else { map(own) });
            Edit::new(range, new.collect::<String>())
        });
        let edits = edits.collect();
        self.edit_areas(areas, edits)
    }

    fn edit_areas(&mut self, areas: &[Area], edits: Vec<Edit>) -> Change {
        let text = self.text();
        let goals = areas.iter().map(|area| match area {
            Area::Lines(lines) => Goal::Line(text.line_start(*lines.start())),
            _ => Goal::At(area.range(text).start),
        });
        let goals = goals.collect();
        self.edit_to(edits, goals)
    }

    /// Applies edits, and sets the cursors to goals in the text before them.
    fn edit_to(&mut self, edits: Vec<Edit>, goals: Vec<Goal>) -> Change {
        self.edit(edits, |text, change| {
            let map = |position| change.map(position, Side::Before);
            let cursors = goals.into_iter().map(|goal| match goal {
                Goal::At(position) => Goal::At(map(position)).cursor(text),
                Goal::Line(position) => Goal::Line(map(position)).cursor(text),
            });
            Selections::new(cursors.collect())
        })
    }

    /// Replaces the content of the areas with a piece. Lines stay apart from the characters around
    /// them, and a piece of one line goes to each line of a block. Lines go below or above a block.
    pub fn replace_areas(
        &mut self,
        areas: &[Area],
        piece: &Piece,
        is_after: bool,
        times: usize,
    ) -> Change {
        let is_lines = piece.shape == Shape::Lines;
        if let ([Area::Block(ranges)], true) = (areas, is_lines) {
            let text = self.text();
            let mut edits: Vec<_> =
                ranges.iter().map(|range| Edit::new(range.clone(), "")).collect();
            let own = if is_after { ranges.last() } else { ranges.first() };
            let line = text.place(own.map_or(0, |range| range.start)).line;
            let (new, breaks) = lines_edit(text, line, &piece.text.repeat(times), is_after);
            let start = new.range.start;
            let place = if is_after { edits.len() } else { 0 };
            edits.insert(place, new);
            return self.edit(edits, |text, change| {
                let start = change.map(start, Side::Before) + breaks;
                Selections::new(vec![Goal::Line(start).cursor(text)])
            });
        }
        let text = self.text();
        let lines = piece.text.repeat(times);
        let content = lines.strip_suffix('\n').filter(|_| is_lines);
        let edits = areas.iter().flat_map(|area| {
            let new = match (area, content) {
                (Area::Lines(_), Some(content)) => content.to_owned(),
                (Area::Lines(_), None) => vec![piece.text.as_str(); times].join("\n"),
                (_, Some(content)) => format!("\n{content}\n"),
                _ => lines.clone(),
            };
            let is_one_line = !new.contains('\n');
            let ranges = area.ranges(text);
            let column = |range: &Range<usize>| text.cluster(range.start);
            let left = ranges.iter().map(column).max().unwrap_or(0);
            let edits = ranges.into_iter().enumerate().map(move |(row, range)| {
                let gets_text = row == 0 || is_one_line && column(&range) == left;
                Edit::new(range, if gets_text { new.as_str() } else { "" })
            });
            edits.collect::<Vec<_>>()
        });
        let edits = edits.collect();
        let is_own_line = content.is_some();
        let starts: Vec<_> =
            areas.iter().map(|area| (area.range(text).start, area.clone())).collect();
        let length = lines.chars().count();
        self.edit(edits, |text, change| {
            let cursors = starts.iter().map(|(start, area)| {
                let start = change.map(*start, Side::Before);
                match area {
                    Area::Lines(_) => Goal::Line(start),
                    _ if is_own_line => Goal::Line(start + 1),
                    _ if lines.contains('\n') => Goal::At(start),
                    _ => Goal::At(start + length.saturating_sub(1)),
                }
                .cursor(text)
            });
            Selections::new(cursors.collect())
        })
    }

    /// Inserts a piece beside each cursor.
    pub fn put(&mut self, piece: &Piece, is_after: bool, times: usize) -> Change {
        let text = self.text();
        let heads: Vec<_> = self.selections().iter().map(|selection| selection.head).collect();
        if piece.shape == Shape::Block {
            let (edits, start) = block_edits(text, heads[0], piece, is_after, times);
            return self.edit(edits, |text, _| Selections::new(vec![Goal::At(start).cursor(text)]));
        }
        let is_lines = piece.shape == Shape::Lines;
        let new = piece.text.repeat(times);
        let (length, breaks) = (new.chars().count(), new.contains('\n'));
        let edits = heads.iter().map(|&head| {
            let line = text.place(head).line;
            let end = text.line_end(line);
            let edit = match (is_lines, is_after) {
                (true, _) => return lines_edit(text, line, &new, is_after),
                (false, true) if head < end => {
                    let next = text.next_character(head);
                    Edit::new(next..next, new.as_str())
                }
                (false, _) => Edit::new(head..head, new.as_str()),
            };
            (edit, 0)
        });
        let edits: Vec<_> = edits.collect();
        let places: Vec<_> =
            edits.iter().map(|(edit, breaks)| (edit.range.start, *breaks)).collect();
        let edits = edits.into_iter().map(|(edit, _)| edit).collect();
        self.edit(edits, |text, change| {
            let cursors = places.iter().map(|&(place, breaks_before)| {
                let start = change.map(place, Side::Before) + breaks_before;
                let goal = match is_lines {
                    true => Goal::Line(start),
                    false if breaks => Goal::At(start),
                    false => Goal::At(start + length.saturating_sub(1)),
                };
                goal.cursor(text)
            });
            Selections::new(cursors.collect())
        })
    }

    /// Joins lines. Without `keeps_space`, one space takes the place of each line break and the
    /// indentation after it. The cursor goes to the last joint.
    pub fn join_lines(&mut self, lines: &RangeInclusive<usize>, keeps_space: bool) -> Change {
        let text = self.text();
        let last = (*lines.end()).min(text.last_line());
        let mut is_empty = true;
        let edits = (*lines.start()..last).map(|line| {
            let end = text.line_end(line);
            if keeps_space {
                return Edit::new(end..end + 1, "");
            }
            let start = text.first_letter(line + 1);
            let next = text.slice(start..text.line_end(line + 1)).chars().next();
            // The indentation of a joined line is gone.
            let is_first = line == *lines.start();
            let own = if is_first { text.line_start(line) } else { text.first_letter(line) };
            let before = text.slice(own..end).chars().next_back();
            is_empty &= before.is_none();
            let is_apart = is_empty
                || before.is_some_and(char::is_whitespace)
                || next.is_none_or(|own| own == ')');
            Edit::new(end..start, if is_apart { "" } else { " " })
        });
        let edits: Vec<_> = edits.collect();
        let Some(goal) = edits.last().map(|edit| Goal::At(edit.range.start)) else {
            return Change::default();
        };
        self.edit_to(edits, vec![goal])
    }
}

/// Returns the edit that inserts lines below or above a line, and the number of line breaks before
/// them. Below a last line without a line break, the new text starts with one.
fn lines_edit(text: &Text, line: usize, lines: &str, is_after: bool) -> (Edit, usize) {
    let (start, end) = (text.line_start(line), text.line_end(line));
    if !is_after {
        (Edit::new(start..start, lines), 0)
    } else if end < text.len() {
        (Edit::new(end + 1..end + 1, lines), 0)
    } else {
        (Edit::new(end..end, format!("\n{}", lines.strip_suffix('\n').unwrap_or(lines))), 1)
    }
}

/// Returns the edits that insert a block at the column of a position, and the position of its start in
/// the new text.
fn block_edits(
    text: &Text,
    head: usize,
    piece: &Piece,
    is_after: bool,
    times: usize,
) -> (Vec<Edit>, usize) {
    let top = text.place(head).line;
    let column = text.cluster(head) + usize::from(is_after && head < text.line_end(top));
    let rows: Vec<_> = piece.text.split('\n').collect();
    let count = |row: &str| row.graphemes(true).count();
    let width = rows.iter().map(|row| count(row)).max().unwrap_or(0);
    let last = text.line_count() - 1;
    // The empty line after the last line break is no line below the block, but the cursor can be in it.
    let ends_with_break = top < last && text.last_line() < last;
    let mut edits: Vec<Edit> = Vec::new();
    for (line, row) in (top..).zip(&rows) {
        let is_new = line > last - usize::from(ends_with_break);
        let length = if is_new { 0 } else { text.cluster(text.line_end(line)) };
        let at = if is_new { text.len() } else { text.cluster_start(line, column) };
        let own = count(row);
        let mut new = " ".repeat(column - column.min(length));
        for turn in 1..=times {
            new.push_str(row);
            if turn < times || column < length {
                new.push_str(&" ".repeat(width - own));
            }
        }
        if is_new {
            new.insert(if ends_with_break { new.len() } else { 0 }, '\n');
        }
        match edits.last_mut().filter(|last| last.range.start == at && is_new) {
            Some(last) => last.text.push_str(&new),
            None => edits.push(Edit::new(at..at, new)),
        }
    }
    (edits, text.cluster_start(top, column))
}
