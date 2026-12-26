//! The changes in the pane below the file, for the message of a commit and for a commit in a list.

use std::collections::BTreeSet;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use text_editor_interface::text::{plain, plain_name};
use text_editor_protocol::{ChangedFile, Committer, WholeCommit};
use text_editor_text::Place;

use super::lines::{Spot, Words, of_diff, of_file, pieces, text};
use crate::documentation::{Documentation, DocumentationPane};
use crate::listing::Tone;
use crate::mode::ModeLine;

/// The width of the labels above the message.
const LABEL: usize = 11;

/// The changes of a commit, with some lines above them.
#[derive(Clone, Debug)]
pub struct DiffPane {
    title: String,
    files: Vec<ChangedFile>,
    /// The lines above the title.
    head: Vec<Words>,
    /// The folded files, and the folded blocks with their files.
    folded: BTreeSet<(usize, Option<usize>)>,
    lines: Vec<(Option<Spot>, Words)>,
    pub text: Documentation,
}

impl DiffPane {
    pub fn new(title: &str, files: Vec<ChangedFile>) -> Self {
        let title = format!("{title} ({})", files.len());
        Self::with("*diff*", title, files, Vec::new())
    }

    /// Creates the `*git show*` pane.
    pub fn of_commit(own: WholeCommit, zone: &TimeZone) -> Self {
        let title = match (own.files.is_empty(), own.parents.len()) {
            (true, 0 | 1) => "No changes".into(),
            (true, _) => "No changes besides those of its parents".into(),
            _ => format!("Changes ({})", own.files.len()),
        };
        let head = head_of(&own, zone);
        Self::with("*git show*", title, own.files, head)
    }

    fn with(name: &str, title: String, files: Vec<ChangedFile>, head: Vec<Words>) -> Self {
        let text = Documentation::of_lines(name, "");
        let mut pane =
            Self { title, files, head, folded: BTreeSet::new(), lines: Vec::new(), text };
        pane.arrange(0);
        pane
    }

    /// Shows what Git and its hooks have written above the changes.
    pub fn set_output(&mut self, output: &str) {
        self.head = output.lines().map(|line| vec![(line.to_owned(), Tone::Plain)]).collect();
        if !output.is_empty() {
            self.head.push(Words::new());
        }
        self.arrange(0);
    }

    /// Writes the lines, and moves the cursor to one of them.
    fn arrange(&mut self, line: usize) {
        let mut lines: Vec<_> = self.head.iter().map(|words| (None, words.clone())).collect();
        lines.push((None, vec![(self.title.clone(), Tone::Head)]));
        for (index, file) in self.files.iter().enumerate() {
            let is_folded = self.folded.contains(&(index, None));
            let mut words = of_file(file);
            if is_folded {
                words.push(("\u{2026}".into(), Tone::Plain));
            }
            lines.push((Some(Spot::File(index)), words));
            if let Some(diff) = file.diff.as_ref().filter(|_| !is_folded) {
                let is_folded = |hunk, _: &_| self.folded.contains(&(index, Some(hunk)));
                let own = of_diff(index, diff, is_folded);
                lines.extend(own.into_iter().map(|(spot, words)| (Some(spot), words)));
            }
        }
        let all: Vec<_> = lines.iter().map(|(_, words)| text(words)).collect();
        self.text.replace(&all.join("\n"), line);
        self.lines = lines;
    }

    fn spot(&self, line: usize) -> Option<Spot> {
        self.lines.get(line)?.0
    }

    /// Folds or unfolds the file or the block at the cursor. Returns whether the line has one.
    pub fn toggle(&mut self) -> bool {
        let Some(spot) = self.spot(self.text.line()) else { return false };
        let (fold, head) = match spot {
            Spot::File(file) | Spot::Note(file) => ((file, None), Spot::File(file)),
            Spot::Hunk { file, hunk } | Spot::Line { file, hunk, .. } => {
                ((file, Some(hunk)), Spot::Hunk { file, hunk })
            }
        };
        if !self.folded.remove(&fold) {
            self.folded.insert(fold);
        }
        // The lines above the fold stay.
        let line = self.lines.iter().position(|(own, _)| *own == Some(head));
        self.arrange(line.unwrap_or_default());
        true
    }

    /// Moves the cursor to the next file or block, or to the last one before it. Returns whether
    /// there is one.
    pub fn step(&mut self, is_down: bool) -> bool {
        let line = self.text.line();
        let is_stop =
            |line: &usize| matches!(self.spot(*line), Some(Spot::File(_) | Spot::Hunk { .. }));
        let next = if is_down {
            (line + 1..self.lines.len()).find(is_stop)
        } else {
            (0..line).rev().find(is_stop)
        };
        if let Some(line) = next {
            self.text.go_to(Place { line, column: 0 });
        }
        next.is_some()
    }

    pub fn pane(&self, is_active: bool) -> DocumentationPane {
        let mut pane = self.text.pane(is_active);
        let view = &self.text.view;
        for row in &mut pane.rows {
            if let Some((_, words)) = self.lines.get(row.line - 1) {
                row.pieces = pieces(words, &(view.left..view.left + view.cells));
                row.parts.clear();
            }
        }
        pane.mode = ModeLine { language: "Git".into(), ..pane.mode };
        pane
    }
}

/// Returns the lines above the changes of a commit, with its author and its message.
fn head_of(own: &WholeCommit, zone: &TimeZone) -> Vec<Words> {
    let WholeCommit { commit, mail, committer, parents, message, .. } = own;
    let line = |label: &str, text: String| {
        vec![(format!("{label:<LABEL$}"), Tone::Quiet), (text, Tone::Plain)]
    };
    let person = |name: &str, mail: &str| format!("{} <{}>", plain_name(name), plain_name(mail));
    let time = |seconds| {
        let time = Timestamp::from_second(seconds).ok();
        time.map_or_default(|time| zone.to_datetime(time).strftime("%b %-d, %Y %H:%M").to_string())
    };
    let mut lines = vec![line("Commit:", commit.id.clone())];
    if !commit.names.is_empty() {
        let names: Vec<_> = commit.names.iter().map(|name| plain_name(name)).collect();
        lines.push(line("Names:", names.join(", ")));
    }
    if parents.len() > 1 {
        lines.push(line("Merges:", parents.join(", ")));
    }
    lines.push(line("Author:", person(&commit.author, mail)));
    lines.push(line("Date:", time(commit.time)));
    if let Some(Committer { name, mail, time: at }) = committer {
        lines.push(line("Committer:", format!("{}, {}", person(name, mail), time(*at))));
    }
    lines.push(Words::new());
    let message = plain(message);
    for (index, text) in message.lines().enumerate() {
        let tone = if index == 0 { Tone::Head } else { Tone::Plain };
        lines.push(vec![(text.to_owned(), tone)]);
    }
    lines.push(Words::new());
    lines
}
