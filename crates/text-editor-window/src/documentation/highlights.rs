//! The highlights of the documentation of a name, or of the preview of a file.

use std::ops::Range;

use text_editor_protocol::{Form, Kind, Passage, Span};
use text_editor_text::Text;

use crate::colors::Colors;
use crate::listing::{Piece, Tone};
use crate::screen::Row;

#[derive(Clone, Debug)]
pub struct Highlights {
    /// The highlights of each line of the text without the line breaks of the wrapping.
    lines: Vec<Vec<Span>>,
    /// The lines that are headings.
    headings: Vec<usize>,
    /// The lines with code that has no highlights yet.
    code: Vec<Range<usize>>,
    /// The highlights of the wrapped text.
    laid: Colors,
}

impl Highlights {
    pub fn new(lines: &[Passage]) -> Self {
        let is_heading = |(_, line): &(usize, &Passage)| line.form == Form::Heading;
        let headings = lines.iter().enumerate().filter(is_heading).map(|(index, _)| index);
        Self {
            headings: headings.collect(),
            code: code_in(lines),
            lines: lines.iter().map(|line| line.names.iter().map(name).collect()).collect(),
            laid: Colors::default(),
        }
    }

    /// Creates the highlights of a text that is only code.
    pub fn of_code(line_count: usize) -> Self {
        Self {
            headings: Vec::new(),
            code: std::iter::once(0..line_count).collect(),
            lines: vec![Vec::new(); line_count],
            laid: Colors::default(),
        }
    }

    pub const fn laid(&self) -> &Colors {
        &self.laid
    }

    /// Returns the pieces of code that have no highlights yet.
    pub fn code(&self, text: &Text) -> Vec<String> {
        let piece = |lines: &Range<usize>| {
            text.slice(text.line_start(lines.start)..text.line_end(lines.end - 1))
        };
        self.code.iter().map(piece).collect()
    }

    /// Stores the highlights of each piece of code.
    pub fn color(&mut self, colors: Vec<Vec<Vec<Span>>>) {
        for (lines, colors) in std::mem::take(&mut self.code).into_iter().zip(colors) {
            for (line, spans) in lines.zip(colors) {
                self.lines[line] = spans;
            }
        }
    }

    /// Divides the highlights among the rows of the wrapped text. `starts` has the columns where the
    /// rows of each line start, except the first one.
    pub fn lay_out(&mut self, starts: &[Vec<usize>], wrapped: &Text) {
        let rows = self.lines.iter().zip(starts).flat_map(|(spans, starts)| split(spans, starts));
        self.laid = Colors::new(wrapped.clone());
        self.laid.receive(0, 0, 0, rows.collect());
    }

    /// Makes a row bold if its line is a heading.
    pub fn mark_heading(&self, row: &mut Row, line: usize) {
        if self.headings.binary_search(&line).is_ok() {
            row.pieces = vec![Piece { cell: 0, text: row.text(), tone: Tone::Head }];
            row.parts.clear();
        }
    }
}

/// Returns the highlight of a name in a text.
fn name(columns: &Range<usize>) -> Span {
    let [start, end] = [columns.start, columns.end].map(|at| u32::try_from(at).unwrap_or(u32::MAX));
    Span { start, end, kind: Kind::Function }
}

/// Returns the ranges of the lines of code that follow each other.
fn code_in(lines: &[Passage]) -> Vec<Range<usize>> {
    let mut code: Vec<Range<usize>> = Vec::new();
    for (index, _) in lines.iter().enumerate().filter(|(_, line)| line.form == Form::Code) {
        match code.last_mut().filter(|last| last.end == index) {
            Some(last) => last.end += 1,
            None => code.push(index..index + 1),
        }
    }
    code
}

/// Divides the highlights of a line among its rows, which start at column 0 and at `starts`.
fn split(spans: &[Span], starts: &[usize]) -> Vec<Vec<Span>> {
    let column = |at: &usize| u32::try_from(*at).unwrap_or(u32::MAX);
    let firsts = std::iter::once(0).chain(starts.iter().map(column));
    let ends = starts.iter().map(column).chain([u32::MAX]);
    let row = |(first, end): (u32, u32)| {
        let inside = spans.iter().filter(|span| span.start < end && span.end > first);
        let moved = |span: &Span| Span {
            start: span.start.max(first) - first,
            end: span.end.min(end) - first,
            ..*span
        };
        inside.map(moved).collect()
    };
    firsts.zip(ends).map(row).collect()
}
