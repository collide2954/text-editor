use std::sync::Arc;

use text_editor_protocol::{Kind, Span};
use text_editor_text::{Change, Edit, Place, Syntax, Text};

type Line = Arc<[Span]>;

/// The syntax highlights of an open file. An edit shifts them immediately, and the host sends
/// recomputed ones later.
#[derive(Clone, Debug, Default)]
pub struct Colors {
    text: Text,
    edits: u64,
    /// The highlights from the host, without the shifts of later edits.
    host: Vec<Line>,
    shown: Vec<Line>,
}

impl Colors {
    pub fn new(text: Text) -> Self {
        Self { text, ..Self::default() }
    }

    pub const fn text(&self) -> &Text {
        &self.text
    }

    pub fn line(&self, line: usize) -> &[Span] {
        self.shown.get(line).map_or(&[], |line| line)
    }

    /// Returns `Kind::Comment` or `Kind::Text` if a position is inside a comment or a string
    /// literal.
    pub fn prose(&self, position: usize) -> Option<Kind> {
        let place = self.text.place(position);
        let is_around = |span: &&Span| {
            (span.start as usize) < place.column && place.column <= span.end as usize
        };
        let span = self.line(place.line).iter().find(is_around)?;
        let start = position - (place.column - span.start as usize);
        let before = self.text.slice(start..position);
        let goes_on = place.column < span.end as usize;
        let is_inside = match span.kind {
            Kind::Comment => goes_on || !(before.ends_with("*/") || before.ends_with("-->")),
            Kind::Text => {
                // A raw string in Rust starts with `r#"`.
                let quoted = before.trim_start_matches(|c: char| c.is_alphabetic() || c == '#');
                let is_opening =
                    quoted.chars().count() == 1 && !self.continues_text(place.line, span);
                goes_on || is_opening || !before.ends_with(['"', '\'', '`', '#'])
            }
            _ => false,
        };
        is_inside.then_some(span.kind)
    }

    /// Whether a span continues a string literal from a line above it.
    fn continues_text(&self, line: usize, span: &Span) -> bool {
        let length = |line| self.text.line_end(line) - self.text.line_start(line);
        let reaches_end = |line: usize| {
            self.line(line).last().is_some_and(|last| {
                matches!(last.kind, Kind::Text | Kind::Constant)
                    && last.end as usize >= length(line)
            })
        };
        let above = (0..line).rev().find(|line| length(*line) > 0);
        span.start == 0 && above.is_some_and(reaches_end)
    }

    /// Returns the syntax of the character at a place, or of the line break at the end of a line.
    pub fn syntax(&self, place: Place) -> Syntax {
        let kind = at(self.line(place.line), place.column).or_else(|| {
            let end = self.text.line_end(place.line);
            (self.text.line_start(place.line) + place.column == end).then(|| self.prose(end))?
        });
        match kind {
            Some(Kind::Comment) => Syntax::Comment,
            // The brackets of a character literal can have the color of a constant.
            Some(Kind::Text | Kind::Constant) => Syntax::Literal,
            Some(Kind::Tag) => Syntax::Tag,
            _ => Syntax::Code,
        }
    }

    pub fn change(&mut self, change: &Change) {
        self.edits += 1;
        if !self.shown.is_empty() {
            for edit in change.edits().iter().rev() {
                self.shift(edit);
            }
        }
        if change.apply(&mut self.text).is_err() {
            self.shown.clear();
        }
    }

    /// Stores the highlights that the host computed after `edits` edits. `lines` replaces the
    /// `removed` lines from `first` on.
    pub fn receive(&mut self, edits: u64, first: usize, removed: usize, lines: Vec<Vec<Span>>) {
        let end = (first + removed).min(self.host.len());
        let first = first.min(end);
        self.host.splice(first..end, lines.into_iter().map(Line::from));
        // Highlights of an older version do not match the current lines. The host sends newer ones
        // soon.
        if edits == self.edits {
            self.shown.clone_from(&self.host);
        }
    }

    fn shift(&mut self, edit: &Edit) {
        let (start, end) = (self.text.place(edit.range.start), self.text.place(edit.range.end));
        let (from, to) = (column(start.column), column(end.column));
        let new_lines = edit.text.matches('\n').count();
        let last = edit.text.rsplit('\n').next().unwrap_or_default().chars().count();
        let last = column(last) + if new_lines == 0 { from } else { 0 };

        let before = self.line(start.line).iter().filter(|span| span.start < from);
        let before = before.map(|span| Span { end: span.end.min(from), ..*span });
        let after = self.line(end.line).iter().filter(|span| span.end > to);
        let after = after.map(|span| Span {
            start: span.start.max(to) - to + last,
            end: span.end - to + last,
            ..*span
        });
        let mut lines: Vec<Vec<Span>> = vec![Vec::new(); new_lines + 1];
        lines[0].extend(before);
        let mut after = after.peekable();
        if new_lines == 0
            && let Some(open) = lines[0].last_mut().filter(|span| span.end == from)
            && let Some(rest) = after.next_if(|span| span.start == last && span.kind == open.kind)
        {
            open.end = rest.end;
        }
        lines[new_lines].extend(after);
        let end = (end.line + 1).min(self.shown.len());
        self.shown.splice(start.line.min(end)..end, lines.into_iter().map(Line::from));
    }
}

fn column(column: usize) -> u32 {
    u32::try_from(column).unwrap_or(u32::MAX)
}

/// Returns the kind of highlight at a column.
pub fn at(spans: &[Span], column: usize) -> Option<Kind> {
    let after = spans.partition_point(|span| span.end as usize <= column);
    spans.get(after).filter(|span| span.start as usize <= column).map(|span| span.kind)
}
