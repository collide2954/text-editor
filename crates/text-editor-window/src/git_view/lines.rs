//! Lines with colors, such as those of a diff.

use std::ops::Range;

use text_editor_interface::text::plain_name;
use text_editor_protocol::{
    ChangeState, ChangedFile, Commit, Diff, Hunk, HunkLine, HunkLineKind, Stash,
};

use crate::listing::{Piece, Tone};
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

/// Returns the line with the state and the name of a file. Only an unusual state has a color.
pub fn of_file(file: &ChangedFile) -> Words {
    let name = shown_name(file);
    let (state, tone) = match &file.state {
        ChangeState::New | ChangeState::NewFolder => ("new file", Tone::New),
        ChangeState::Modified => ("modified", Tone::Quiet),
        ChangeState::Deleted => ("deleted", Tone::Danger),
        ChangeState::Renamed { .. } => ("renamed", Tone::Quiet),
        ChangeState::Retyped => ("new type", Tone::Quiet),
        ChangeState::Submodule => ("submodule", Tone::Quiet),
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

/// The place of a line in some changed files. The numbers are indexes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    File(usize),
    /// A line above the blocks of a file, such as the one about its mode.
    Note(usize),
    Hunk {
        file: usize,
        hunk: usize,
    },
    Line {
        file: usize,
        hunk: usize,
        line: usize,
    },
}

/// Returns the lines of a diff below the name of its file. A folded block has only its first line.
pub fn of_diff(
    file: usize,
    diff: &Diff,
    is_folded: impl Fn(usize, &Hunk) -> bool,
) -> Vec<(Spot, Words)> {
    let note = |note: &String| (Spot::Note(file), vec![(note.clone(), Tone::Quiet)]);
    let mut lines: Vec<_> = diff.notes.iter().map(note).collect();
    for (hunk, own) in diff.hunks.iter().enumerate() {
        let is_folded = is_folded(hunk, own);
        let end = if is_folded { "\u{2026}" } else { "" };
        lines.push((Spot::Hunk { file, hunk }, vec![(format!("{}{end}", own.head), Tone::Quiet)]));
        if !is_folded {
            let line = |(line, own): (usize, &HunkLine)| {
                (Spot::Line { file, hunk, line }, of_hunk_line(own.kind, &own.text))
            };
            lines.extend(own.lines.iter().enumerate().map(line));
        }
    }
    lines
}

/// Returns the lines of a list of commits. Branches and tags are before the title of their commit.
pub fn of_commits(commits: &[Commit]) -> impl Iterator<Item = Words> {
    // Git makes a short hash longer if another object starts with the same digits.
    let width = commits.iter().map(|commit| commit.short.len()).max().unwrap_or_default();
    commits.iter().map(move |commit| {
        let mut words = vec![(format!("{:width$}  ", commit.short), Tone::Quiet)];
        let names = commit.names.iter().map(|name| (format!("{} ", plain_name(name)), Tone::Head));
        words.extend(names);
        words.push((plain_name(&commit.title), Tone::Plain));
        words
    })
}

/// Returns the name that Git has for an entry in the stash. The newest one has the index 0.
pub fn stash_name(index: usize) -> String {
    format!("stash@{{{index}}}")
}

/// Returns the lines of the stash.
pub fn of_stashes(stashes: &[Stash]) -> impl Iterator<Item = Words> {
    let width = stash_name(stashes.len().saturating_sub(1)).len();
    stashes.iter().enumerate().map(move |(index, own)| {
        let name = format!("{:width$}  ", stash_name(index));
        vec![(name, Tone::Quiet), (plain_name(&own.title), Tone::Plain)]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_longer_hash_does_not_move_its_title() {
        let commit = |short: &str, names: &[&str]| Commit {
            id: short.repeat(5),
            short: short.into(),
            title: "Title".into(),
            author: "Test".into(),
            time: 0,
            names: names.iter().map(|name| (*name).into()).collect(),
        };
        let list = [commit("5134b3d4", &["main"]), commit("3f6877b", &[])];
        let lines: Vec<_> = of_commits(&list).map(|words| text(&words)).collect();
        assert_eq!(lines, ["5134b3d4  main Title", "3f6877b   Title"]);
    }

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
