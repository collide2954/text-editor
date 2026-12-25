use std::sync::Arc;

use text_editor_protocol::{Kind, Span};
use text_editor_text::{Change, Edit, Text};

type Line = Arc<[Span]>;

/// The colors of the open file. A change moves them at once, and the host corrects them later.
#[derive(Clone, Debug, Default)]
pub struct Colors {
    text: Text,
    edits: u64,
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

    /// Takes the lines that the host colored after some number of edits.
    pub fn receive(&mut self, edits: u64, first: usize, removed: usize, lines: Vec<Vec<Span>>) {
        let end = (first + removed).min(self.host.len());
        let first = first.min(end);
        self.host.splice(first..end, lines.into_iter().map(Line::from));
        // Older colors do not fit the lines of today. The host sends the next ones soon.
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

/// The kind of the character in a column.
pub fn at(spans: &[Span], column: usize) -> Option<Kind> {
    let after = spans.partition_point(|span| span.end as usize <= column);
    spans.get(after).filter(|span| span.start as usize <= column).map(|span| span.kind)
}
