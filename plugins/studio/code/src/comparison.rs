//! The lines of a comparison, with the results for each value next to each other.

use text_editor_interface::text::length;
use text_editor_interface::{Line, PictureId, Piece, Strip, Tone, cell};

use crate::desk::Comparison;
use crate::kernel::Picture;
use crate::layout::{lay_out, line};

/// Number of cells between two results.
const GAP: usize = 4;
/// The item of the line with the values, which is not the ID of a cell. The editor keeps the cursor in
/// the line of an item, so this line stays at the top while the results below it grow.
pub const HEAD: u64 = 0;

/// The lines of a view, and the pictures that are not the first one in their line.
#[derive(Debug, Default)]
pub struct Page {
    pub lines: Vec<Line>,
    pub beside: Vec<(u32, Strip)>,
}

impl From<Vec<Line>> for Page {
    fn from(lines: Vec<Line>) -> Self {
        Self { lines, beside: Vec::new() }
    }
}

impl Page {
    /// Adds a line with a part for each column, which starts at the cell in `starts`.
    fn add(&mut self, columns: Vec<Option<Line>>, starts: &[usize], item: Option<u64>) {
        let mut own = Line { item, ..Line::default() };
        let number = u32::try_from(self.lines.len()).unwrap_or(u32::MAX);
        for (column, start) in columns.into_iter().zip(starts) {
            let Some(Line { pieces, strip, .. }) = column else { continue };
            let moved = |own: u16| cell(usize::from(own) + start);
            own.pieces.extend(pieces.into_iter().map(|own| Piece { cell: moved(own.cell), ..own }));
            if let Some(strip) = strip.map(|own| Strip { cell: moved(own.cell), ..own }) {
                if own.strip.is_none() {
                    own.strip = Some(strip);
                } else {
                    self.beside.push((number, strip));
                }
            }
        }
        self.lines.push(own);
    }
}

/// Lays out a comparison in a pane with the width `room`. `area` returns the ID of a picture and its
/// size in cells, which is at most as wide as its second argument.
pub fn lay_out_comparison(
    Comparison { name, values, runs, cells }: &Comparison<'_>,
    room: usize,
    mut area: impl FnMut(&Picture, usize) -> Option<(PictureId, [usize; 2])>,
) -> Page {
    let most = (room / values.len().max(1)).saturating_sub(GAP).max(1);
    let heads: Vec<_> =
        values.iter().map(|value| line(&format!("{name} = {value}"), Tone::Head)).collect();
    let mut laid_out = Vec::new();
    for cell in cells {
        let mut columns = Vec::new();
        for contents in &cell.results {
            let parts = contents.map_or(&[][..], |contents| &contents.parts);
            columns.push(lay_out(parts, |picture| area(picture, most)));
        }
        laid_out.push((cell, columns));
    }
    let mut starts = vec![0];
    for (column, head) in heads.iter().enumerate() {
        let own = laid_out.iter().filter_map(|(_, columns)| columns.get(column)).flatten();
        let width = own.map(width).fold(width(head), usize::max);
        starts.push(starts[column] + width + GAP);
    }
    let mut page = Page::default();
    page.add(heads.into_iter().map(Some).collect(), &starts, Some(HEAD));
    for (cell, columns) in laid_out {
        let item = Some(cell.cell.0.into());
        let title = cell.name.map_or_else(|| format!("Line {}", cell.line + 1), str::to_owned);
        page.lines.push(Line::default());
        page.lines.push(Line { item, ..line(&title, Tone::Quiet) });
        let height = columns.iter().map(Vec::len).max().unwrap_or_default();
        for row in 0..height {
            let own = columns.iter().map(|column| {
                let line = column.get(row).cloned()?;
                Some(mark_changes(line, row, &columns[0]))
            });
            page.add(own.collect(), &starts, item);
        }
    }
    if *runs {
        page.lines.push(line("Running", Tone::Quiet));
    }
    page
}

/// Returns the number of cells that a line covers.
fn width(line: &Line) -> usize {
    let pieces = line.pieces.iter().map(|own| usize::from(own.cell) + length(&own.text));
    let strip = line.strip.iter().map(|own| usize::from(own.cell) + usize::from(own.width));
    pieces.chain(strip).max().unwrap_or_default()
}

/// Returns the label of a row of a table, which is quiet and before the values.
fn label(line: &Line) -> impl Iterator<Item = &str> {
    let count = line.pieces.iter().take_while(|own| own.tone == Tone::Quiet).count();
    let is_row = count < line.pieces.len();
    line.pieces.iter().take(if is_row { count } else { 0 }).map(|own| &*own.text)
}

/// Marks the numbers in the line `row` of a result that differ from those in the lines `own`. A row of a
/// table is compared with the one that has the same label, and another line with the one in the same
/// place. The numbers are compared in their order.
fn mark_changes(line: Line, row: usize, own: &[Line]) -> Line {
    let is_same = |own: &&Line| label(own).eq(label(&line));
    let same = own.get(row).filter(is_same).or_else(|| own.iter().find(is_same));
    let has_label = label(&line).next().is_some();
    let texts: Vec<&str> = match if has_label { same } else { own.get(row) } {
        Some(own) => own.pieces.iter().map(|own| &*own.text).collect(),
        // All numbers of a new row are new, but not those in its label.
        None if has_label => label(&line).collect(),
        None => return line,
    };
    let words = texts.into_iter().flat_map(numbers);
    let mut words = words.filter_map(|(word, is_number)| is_number.then_some(word));
    let mut pieces: Vec<Piece> = Vec::new();
    for Piece { cell, text, tone } in &line.pieces {
        let mut at = usize::from(*cell);
        let mut is_first = true;
        for (word, is_number) in numbers(text) {
            let is_same = !is_number || words.next() == Some(word);
            let tone = if is_same { *tone } else { Tone::Differs };
            match pieces.last_mut() {
                Some(last) if last.tone == tone && !is_first => last.text.push_str(word),
                _ => pieces.push(Piece::new(at, word, tone)),
            }
            (at, is_first) = (at + length(word), false);
        }
    }
    Line { pieces, ..line }
}

/// Splits a string into numbers and the text between them. A digit in a name such as `x1` is not a
/// number.
fn numbers(text: &str) -> Vec<(&str, bool)> {
    let mut parts = Vec::new();
    let (mut start, mut last) = (0, ' ');
    let mut characters = text.char_indices().peekable();
    while let Some((index, character)) = characters.next() {
        let before = std::mem::replace(&mut last, character);
        let is_start = character.is_ascii_digit() && !before.is_alphanumeric() && before != '_';
        if !is_start {
            continue;
        }
        let first = if before == '-' { index - 1 } else { index };
        if first > start {
            parts.push((&text[start..first], false));
        }
        let mut end = index + 1;
        while let Some((next, character)) = characters.next_if(|&(next, character)| {
            let follows =
                text[next + character.len_utf8()..].starts_with(|c: char| c.is_ascii_digit());
            character.is_ascii_alphanumeric()
                || matches!(character, '.' | ',') && follows
                || matches!(character, '-' | '+') && last.eq_ignore_ascii_case(&'e') && follows
        }) {
            (end, last) = (next + 1, character);
        }
        parts.push((&text[first..end], true));
        start = end;
    }
    if start < text.len() {
        parts.push((&text[start..], false));
    }
    parts
}

#[cfg(test)]
mod tests {
    use std::slice;

    use super::*;
    use crate::cells::CellId;
    use crate::contents::{Contents, Part};
    use crate::desk::Compared;
    use crate::kernel::Table;
    use crate::layout::lay_out_table;

    fn plain(text: &str) -> Line {
        line(text, Tone::Plain)
    }

    #[test]
    fn numbers_end_before_a_sign_or_a_word() {
        let split = |text| {
            let parts = numbers(text).into_iter();
            parts.filter_map(|(word, is_number)| is_number.then_some(word)).collect::<Vec<_>>()
        };
        assert_eq!(split("a 1.5, -2 x1 3e-4. (7)"), ["1.5", "-2", "3e-4", "7"]);
        assert_eq!(split("1,204 é5 10%"), ["1,204", "10"]);
        let whole: String = numbers("a -1 é b2, 3.").iter().map(|(word, _)| *word).collect();
        assert_eq!(whole, "a -1 é b2, 3.");
    }

    #[test]
    fn only_changed_numbers_are_marked() {
        let own = plain("mean 41.5 of 3");
        let new = mark_changes(plain("mean 38.25 of 3"), 0, slice::from_ref(&own));
        let pieces: Vec<_> =
            new.pieces.iter().map(|piece| (piece.cell, &*piece.text, piece.tone)).collect();
        let wanted =
            [(0, "mean ", Tone::Plain), (5, "38.25", Tone::Differs), (10, " of 3", Tone::Plain)];
        assert_eq!(pieces, wanted);
        assert_eq!(mark_changes(own.clone(), 0, slice::from_ref(&own)), own);
        assert_eq!(mark_changes(own.clone(), 0, &[]), own);
        let more = mark_changes(plain("1 2"), 0, &[plain("1")]);
        assert_eq!(more.pieces[1].tone, Tone::Differs);
    }

    #[test]
    fn a_row_is_compared_with_the_one_of_the_same_label() {
        let table = |labels: usize, rows: &[[&str; 2]]| {
            let rows = rows.iter().map(|row| row.map(str::to_owned).into()).collect();
            lay_out_table(&Table { rows, labels, ..Table::default() })
        };
        let marked = |labels: usize| {
            let own = table(labels, &[["0", "5"], ["3", "7"]]);
            let new = table(labels, &[["0", "5"], ["1", "6"], ["3", "8"]]).into_iter().enumerate();
            let marked = |line: Line| {
                let pieces = line.pieces.into_iter().filter(|piece| piece.tone == Tone::Differs);
                pieces.map(|piece| piece.text).collect::<Vec<_>>().concat()
            };
            let new = new.map(|(row, line)| marked(mark_changes(line, row, &own)));
            new.collect::<Vec<_>>()
        };
        assert_eq!(marked(1), ["", "6", "8"]);
        assert_eq!(marked(0), ["", "16", ""]);
    }

    #[test]
    fn results_and_pictures_are_next_to_each_other() {
        let contents = |text: &str, id| {
            let picture = Part::Picture(Picture { id: PictureId(id), bytes: [].into() });
            let text = Part::Line { text: text.into(), tone: Tone::Plain };
            Contents { parts: vec![text, picture], digest: 0 }
        };
        let own = [contents("a longer line 1", 1), contents("line 2", 2)];
        let compared = |results| Compared { cell: CellId(5), name: None, line: 8, results };
        let values = ["40", "50", "60"].map(str::to_owned);
        let results = vec![Some(&own[0]), Some(&own[1]), None];
        let cells = vec![compared(results)];
        let comparison = Comparison { name: "limit", values: &values, runs: true, cells };
        // Each of the three results has a third of the pane.
        let area = |own: &Picture, most: usize| {
            assert_eq!(most, 16);
            Some((own.id, [16, 2]))
        };
        let Page { lines, beside } = lay_out_comparison(&comparison, 60, area);
        let texts = |line: &Line| {
            let pieces = line.pieces.iter().map(|own| (own.cell, own.text.clone()));
            pieces.collect::<Vec<_>>()
        };
        let texts: Vec<_> = lines.iter().map(texts).collect();
        let wanted: [&[(u16, &str)]; 7] = [
            &[(0, "limit = 40"), (20, "limit = 50"), (40, "limit = 60")],
            &[],
            &[(0, "Line 9")],
            &[(0, "a longer line "), (14, "1"), (20, "line "), (25, "2")],
            &[],
            &[],
            &[(0, "Running")],
        ];
        let wanted = wanted.map(|own| own.iter().map(|(at, text)| (*at, (*text).to_owned())));
        let mut wanted = wanted.map(Iterator::collect::<Vec<_>>);
        // The first result is not split, because it is the one for the value in the text.
        wanted[3].splice(..2, [(0, "a longer line 1".to_owned())]);
        assert_eq!(texts, wanted);
        let strip =
            |id, cell, row| Strip { picture: PictureId(id), cell, width: 16, height: 2, row };
        assert_eq!(
            [4, 5].map(|own: usize| lines[own].strip),
            [0, 1].map(|row| Some(strip(1, 0, row)))
        );
        assert_eq!(beside, [(4, strip(2, 20, 0)), (5, strip(2, 20, 1))]);
        assert_eq!(lines.iter().filter(|line| line.item == Some(5)).count(), 4);
    }
}
