//! Lines with colors, such as those of a diff.

use std::ops::Range;

use text_editor_interface::text::plain_name;
use text_editor_protocol::{ChangeState, ChangedFile, Diff, HunkLineKind};

use crate::documentation::{Documentation, DocumentationPane};
use crate::listing::{Piece, Tone};
use crate::mode::ModeLine;
use crate::screen::{length, visible};

/// The width of the state before the name of a file, with the space after it.
const STATE: usize = 11;

/// The words of a line with their tones. Only a line with one word can have a tab.
pub type Words = Vec<(String, Tone)>;

pub fn text(words: &[(String, Tone)]) -> String {
    words.iter().map(|(text, _)| text.as_str()).collect()
}

/// Returns the pieces of a line that are visible in a range of cells.
pub fn pieces(words: &[(String, Tone)], shown: &Range<usize>) -> Vec<Piece> {
    let mut start = 0;
    let piece = |(text, tone): &(String, Tone)| {
        let own = shown.start.saturating_sub(start)..shown.end.saturating_sub(start);
        let cell = start.max(shown.start) - shown.start;
        start += length(text);
        let (first, text) = visible(text, &own)?;
        Some(Piece { cell: cell + first, text, tone: *tone })
    };
    words.iter().filter_map(piece).collect()
}

/// Returns the path of a change without control characters. A folder ends with a slash.
pub fn shown_name(file: &ChangedFile) -> String {
    let end = if file.state == ChangeState::NewFolder { "/" } else { "" };
    plain_name(&file.path) + end
}

/// Returns the line with the state and the name of a file.
pub fn of_file(file: &ChangedFile) -> Words {
    let name = shown_name(file);
    let (state, tone) = match &file.state {
        ChangeState::New | ChangeState::NewFolder => ("new file", Tone::New),
        ChangeState::Modified => ("modified", Tone::Changed),
        ChangeState::Deleted => ("deleted", Tone::Danger),
        ChangeState::Renamed { .. } => ("renamed", Tone::Changed),
        ChangeState::Retyped => ("new type", Tone::Changed),
        ChangeState::Submodule => ("submodule", Tone::Changed),
        ChangeState::Conflict { .. } => ("conflict", Tone::Danger),
    };
    let name = match &file.state {
        ChangeState::Renamed { from } => format!("{} -> {name}", plain_name(from)),
        _ => name,
    };
    vec![(format!("{state:<STATE$}"), tone), (name, Tone::Plain)]
}

pub fn of_hunk_line(kind: HunkLineKind, text: &str) -> Words {
    let tone = match kind {
        HunkLineKind::Kept => Tone::Plain,
        HunkLineKind::Old => Tone::Danger,
        HunkLineKind::New => Tone::New,
        HunkLineKind::Note => Tone::Quiet,
    };
    vec![(text.to_owned(), tone)]
}

/// Returns all lines of a diff.
fn of_diff(diff: &Diff) -> impl Iterator<Item = Words> {
    let notes = diff.notes.iter().map(|note| vec![(note.clone(), Tone::Quiet)]);
    let hunks = diff.hunks.iter().flat_map(|hunk| {
        let head = vec![(hunk.head.clone(), Tone::Quiet)];
        let lines = hunk.lines.iter().map(|line| of_hunk_line(line.kind, &line.text));
        [head].into_iter().chain(lines)
    });
    notes.chain(hunks)
}

/// The changes of a commit in the pane below its message.
#[derive(Clone, Debug)]
pub struct DiffPane {
    title: &'static str,
    files: Vec<ChangedFile>,
    lines: Vec<Words>,
    pub text: Documentation,
}

impl DiffPane {
    pub fn new(title: &'static str, files: Vec<ChangedFile>) -> Self {
        let mut pane = Self { title, files, lines: Vec::new(), text: Documentation::default() };
        pane.set_output("");
        pane
    }

    /// Shows what Git and its hooks have written above the changes.
    pub fn set_output(&mut self, output: &str) {
        let mut lines: Vec<Words> = Vec::new();
        if !output.is_empty() {
            lines.extend(output.lines().map(|line| vec![(line.to_owned(), Tone::Plain)]));
            lines.push(Words::new());
        }
        lines.push(vec![(format!("{} ({})", self.title, self.files.len()), Tone::Head)]);
        for file in &self.files {
            lines.push(of_file(file));
            lines.extend(file.diff.iter().flat_map(of_diff));
        }
        let all: Vec<_> = lines.iter().map(|words| text(words)).collect();
        self.text = Documentation::of_lines("*diff*", &all.join("\n"));
        self.lines = lines;
    }

    pub fn pane(&self, is_active: bool) -> DocumentationPane {
        let mut pane = self.text.pane(is_active);
        let view = &self.text.view;
        for row in &mut pane.rows {
            if let Some(words) = self.lines.get(row.line - 1) {
                row.pieces = pieces(words, &(view.left..view.left + view.cells));
                row.parts.clear();
            }
        }
        pane.mode = ModeLine { language: "Git".into(), ..pane.mode };
        pane
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scrolled_line_keeps_its_cells() {
        let words = vec![("modified   ".to_owned(), Tone::Changed), ("ab".into(), Tone::Plain)];
        let piece = |cell, text: &str, tone| Piece { cell, text: text.into(), tone };
        assert_eq!(
            pieces(&words, &(0..12)),
            [piece(0, "modified   ", Tone::Changed), piece(11, "a", Tone::Plain)]
        );
        assert_eq!(
            pieces(&words, &(9..20)),
            [piece(0, "  ", Tone::Changed), piece(2, "ab", Tone::Plain)]
        );
        assert_eq!(pieces(&words, &(12..20)), [piece(0, "b", Tone::Plain)]);
        // The tab ends at the next multiple of four, counted from the sign.
        let words = of_hunk_line(HunkLineKind::New, "+\ta");
        assert_eq!(pieces(&words, &(0..9)), [piece(0, "+   a", Tone::New)]);
        assert_eq!(pieces(&words, &(2..9)), [piece(0, "  a", Tone::New)]);
    }
}
