//! The lines of a result.

use text_editor_interface::text::{cut, length, plain_name};
use text_editor_interface::{Line, PictureId, Piece, Strip, Tone, cell};

use crate::contents::Part;
use crate::kernel::{Picture, Table};

/// Number of cells between two columns.
pub const GAP: usize = 2;
/// Maximum width of a column of a table in cells.
pub const WIDEST: usize = 48;
/// Number of cells between two tab stops.
const TAB: usize = 4;

/// Returns the lines of a result. `area` returns the ID of a picture in the editor and its size in
/// cells, or `None` if it cannot be shown.
pub fn lay_out(
    parts: &[Part],
    mut area: impl FnMut(&Picture) -> Option<(PictureId, [usize; 2])>,
) -> Vec<Line> {
    let mut lines = Vec::new();
    for part in parts {
        match part {
            Part::Line { text, tone } => lines.push(line(&with_spaces(text), *tone)),
            Part::Table(table) => lines.extend(lay_out_table(table)),
            Part::Page(name, _) => {
                let text = format!("{name}, C-c C-o opens it in the browser");
                lines.push(line(&text, Tone::Quiet));
            }
            Part::Picture(picture) => match area(picture) {
                Some((id, area)) => lines.extend(rows(id, area)),
                None => lines.push(line("This picture cannot be shown", Tone::Quiet)),
            },
        }
    }
    lines
}

pub fn line(text: &str, tone: Tone) -> Line {
    let piece = Some(Piece::new(0, text, tone)).filter(|piece| !piece.text.is_empty());
    Line { pieces: piece.into_iter().collect(), ..Line::default() }
}

/// Replaces the tabs, so that the text after them starts at the same cells as in a terminal.
fn with_spaces(text: &str) -> String {
    let mut parts = text.split('\t');
    let mut result = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        result.push_str(&" ".repeat(TAB - length(&result) % TAB));
        result.push_str(part);
    }
    result
}

/// Returns a line for each row of a picture.
fn rows(picture: PictureId, area: [usize; 2]) -> impl Iterator<Item = Line> {
    let [width, height] = area.map(cell);
    (0..height).map(move |row| Line {
        strip: Some(Strip { picture, cell: 0, width, height, row }),
        ..Line::default()
    })
}

/// Lays out a table, with the numbers at the right of their columns. The first line of the header is
/// bold.
pub fn lay_out_table(table: &Table) -> Vec<Line> {
    lay_out_columns(table, &[])
}

/// Returns the lines of a table whose first columns have at least the widths `least`. Their texts start
/// at the same cell, also if they are numbers.
pub fn lay_out_columns(table: &Table, least: &[usize]) -> Vec<Line> {
    let Table { heads, rows, labels, note } = table;
    let count = heads.iter().chain(rows).map(Vec::len).max().unwrap_or_default();
    let columns: Vec<_> = (0..count)
        .map(|column| {
            let words = |rows: &[Vec<String>]| {
                let words = rows.iter().filter_map(|row| row.get(column));
                words.map(|word| length(word).min(WIDEST)).max().unwrap_or_default()
            };
            let mut own = rows.iter().filter_map(|row| row.get(column)).peekable();
            let is_right = own.peek().is_some() && own.all(|word| is_number(word));
            let width = words(heads).max(words(rows));
            match least.get(column) {
                Some(least) => (width.max(*least), false),
                None => (width, is_right),
            }
        })
        .collect();
    let row = |row: &Vec<String>, tone: Tone, is_head: bool| {
        let mut pieces = Vec::new();
        let mut at = 0;
        for (column, (word, &(width, is_right))) in row.iter().zip(&columns).enumerate() {
            let word = cut(&plain_name(word), WIDEST);
            let gap = if is_right { width.saturating_sub(length(&word)) } else { 0 };
            let is_label = column < *labels && !is_head;
            if !word.is_empty() {
                pieces.push(Piece::new(at + gap, word, if is_label { Tone::Quiet } else { tone }));
            }
            at += width + GAP;
        }
        Line { pieces, ..Line::default() }
    };
    let heads = heads.iter().enumerate();
    let heads =
        heads.map(|(index, own)| row(own, if index == 0 { Tone::Head } else { Tone::Quiet }, true));
    let rows = rows.iter().map(|own| row(own, Tone::Plain, false));
    let note = Some(note).filter(|note| !note.is_empty()).map(|note| line(note, Tone::Quiet));
    heads.chain(rows).chain(note).collect()
}

/// Whether a value belongs to the right of its column. This includes missing numbers.
fn is_number(word: &str) -> bool {
    let word = word.trim();
    let is_missing =
        matches!(word, "" | "\u{2026}" | "..." | "NaN" | "nan" | "None" | "null" | "<NA>");
    is_missing || word.trim_end_matches('%').replace([',', '_'], "").parse::<f64>().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contents::Page;

    fn words(rows: &[&[&str]]) -> Vec<Vec<String>> {
        rows.iter().map(|row| row.iter().map(|word| (*word).to_owned()).collect()).collect()
    }

    fn text(line: &Line) -> String {
        line.pieces.iter().fold(String::new(), |mut text, piece| {
            text.push_str(&" ".repeat(usize::from(piece.cell) - length(&text)));
            text + &piece.text
        })
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(text).collect()
    }

    #[test]
    fn numbers_are_at_the_right_of_their_column() {
        let table = Table {
            heads: words(&[&["", "site", "minutes"], &["", "str", "f64"]]),
            rows: words(&[
                &["0", "north", "41.5"],
                &["10", "south", "1,038.2"],
                &["11", "", "NaN"],
            ]),
            labels: 1,
            note: "3 rows".into(),
        };
        let lines = lay_out_table(&table);
        let wanted = [
            "    site   minutes",
            "    str        f64",
            " 0  north     41.5",
            "10  south  1,038.2",
            "11             NaN",
            "3 rows",
        ];
        assert_eq!(texts(&lines), wanted);
        let tones = |line: &Line| line.pieces.iter().map(|piece| piece.tone).collect::<Vec<_>>();
        assert_eq!(tones(&lines[0]), [Tone::Head; 2]);
        assert_eq!(tones(&lines[1]), [Tone::Quiet; 2]);
        assert_eq!(tones(&lines[2]), [Tone::Quiet, Tone::Plain, Tone::Plain]);
    }

    #[test]
    fn a_long_value_is_cut_and_a_line_break_is_a_space() {
        let rows = words(&[&["a\nb", &"x".repeat(100), "1"]]);
        let lines = lay_out_table(&Table { rows, ..Table::default() });
        assert_eq!(length(&text(&lines[0])), 3 + GAP + WIDEST + GAP + 1);
        assert!(text(&lines[0]).starts_with("a b  xxx"));
    }

    #[test]
    fn a_tab_ends_at_the_next_stop() {
        let part = |text: &str| Part::Line { text: text.into(), tone: Tone::Plain };
        let lines = lay_out(&["a\tb", "\t\tb", "abcd\te", ""].map(part), |_| None);
        assert_eq!(texts(&lines), ["a   b", "        b", "abcd    e", ""]);
    }

    #[test]
    fn a_picture_covers_rows() {
        let picture = |id| Picture { id: PictureId(id), bytes: [].into() };
        let parts = [1, 2].map(|id| Part::Picture(picture(id)));
        let lines = lay_out(&parts, |own| (*own == picture(1)).then_some((own.id, [10, 2])));
        let strip = |row| Strip { picture: PictureId(1), cell: 0, width: 10, height: 2, row };
        assert_eq!([lines[0].strip, lines[1].strip], [0, 1].map(|row| Some(strip(row))));
        assert_eq!(texts(&lines), ["", "", "This picture cannot be shown"]);
        let page = Part::Page("Page", Page::Html("<p>".into()));
        let lines = lay_out(&[page], |_| None);
        assert_eq!(texts(&lines), ["Page, C-c C-o opens it in the browser"]);
    }
}
