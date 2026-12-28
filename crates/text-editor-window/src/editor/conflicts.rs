//! The merge conflicts in a file. The rows show the versions in two colors with the names of their
//! branches, and a question takes one of them or both.

use text_editor_interface::text::plain_name;
use text_editor_protocol::{Kind, StepKind};
use text_editor_text::Place;

use super::git_view::{GitQuestion, many};
use super::options::Pick;
use super::{Editor, Effect};
use crate::conflicts::{Conflict, Spot, Taken, Version, name_after};
use crate::file::File;
use crate::screen::{Part, Row, visible};

/// An answer to the question about a conflict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Solving {
    Take(Taken),
    Next,
    Previous,
}

impl Editor {
    /// Moves to the conflict at the cursor or after it, and opens the question about its versions.
    pub(super) fn ask_about_conflict(&mut self) {
        let file = self.file();
        if file.conflicts.is_empty() {
            self.message = "No conflicts here".into();
            return;
        }
        let next = file.conflicts.next(self.line_of_cursor());
        self.ask_which_version(next % file.conflicts.len());
    }

    fn line_of_cursor(&self) -> usize {
        let file = self.file();
        file.document.text().place(file.cursor()).line
    }

    fn ask_which_version(&mut self, index: usize) {
        let (file, all) = (self.file(), &self.file().conflicts);
        let Some(own) = all.get(index) else { return };
        let position = file.document.text().line_start(own.first_line());
        let name = |version, other: &str| {
            let name = self.name_of_version(own, version);
            // The mark of a commit is its hash and its title in brackets. The hash is enough here.
            let name = name.split_once(" (").map_or(name.as_str(), |(hash, _)| hash);
            if name.is_empty() { other.to_owned() } else { plain_name(name) }
        };
        let upper = name(Version::Upper, "the upper one");
        let lower = name(Version::Lower, "the lower one");
        let label = format!("Conflict {} of {}. Take", index + 1, all.len());
        let has_others = all.len() > 1;
        let pick = |letter, name, help: &str, act| {
            let applies = matches!(act, Solving::Take(_));
            Pick { letter, name, help: help.into(), applies, act: GitQuestion::Conflict(act) }
        };
        let take = |letter, name, help, taken| pick(letter, name, help, Solving::Take(taken));
        let mut offers = vec![
            take('u', upper, "Removes the lower version.", Taken::One(Version::Upper)),
            take('l', lower, "Removes the upper version.", Taken::One(Version::Lower)),
            take('b', "both".into(), "Removes only the marks of Git.", Taken::Both),
        ];
        let only = "This is the only conflict.";
        for (letter, name, help, act) in [
            ('n', "the next one", "Skips this conflict.", Solving::Next),
            ('p', "the previous one", "Returns to the conflict above.", Solving::Previous),
        ] {
            offers.push(pick(letter, name.into(), if has_others { help } else { only }, act));
        }
        let mut prompt = Self::with_options(&label, offers);
        if has_others {
            prompt.label.push_str("n goes to the next one. ");
        }
        let current = self.current;
        self.go_to(current, position);
        self.prompt = Some(prompt);
    }

    /// Runs the answer for the conflict at the cursor, and asks about the next one.
    pub(super) fn solve_conflict(&mut self, act: Solving) -> Vec<Effect> {
        let (line, file) = (self.line_of_cursor(), self.file());
        let (count, index) = (file.conflicts.len(), file.conflicts.next(line));
        let Some((own, _)) = file.conflicts.around(line) else {
            self.message = "The conflict is no longer here".into();
            return Vec::new();
        };
        let taken = match act {
            Solving::Take(taken) => taken,
            Solving::Next => {
                self.ask_which_version((index + 1) % count);
                return Vec::new();
            }
            Solving::Previous => {
                self.ask_which_version((index + count - 1) % count);
                return Vec::new();
            }
        };
        let change = own.take(taken, file.document.text());
        let effects = self.change(self.current, &change, None);
        let count = self.file().conflicts.len();
        if count == 0 {
            let name = self.file().name();
            self.message = format!("No more conflicts in {name}. Save and stage it");
        } else {
            self.ask_which_version(index % count);
        }
        effects
    }

    /// Moves to the first conflict of a file that `*git*` has opened.
    pub(super) fn go_to_conflict(&mut self, index: usize) {
        let file = &self.files[index];
        let line = file.conflicts.get(0).map_or(0, Conflict::first_line);
        let count = u64::try_from(file.conflicts.len()).unwrap_or(u64::MAX);
        self.go_to_place(index, Place { line, column: 0 });
        if count > 0 && self.prompt.is_none() {
            let count = many(count, "conflict");
            self.message = format!("{count}. C-c m takes one version or both");
        }
    }

    /// Returns the name after the marks of a version. `HEAD` is the current branch, and in a rebase it
    /// is the branch with the new base.
    fn name_of_version(&self, own: &Conflict, version: Version) -> String {
        let file = self.file();
        let line = file.document.text().line(own.name_line(version)).unwrap_or_default();
        match name_after(&line) {
            "HEAD" => self.name_of_head().unwrap_or_else(|| "HEAD".into()),
            name => name.to_owned(),
        }
    }

    fn name_of_head(&self) -> Option<String> {
        let stopped = self.step_around(self.file().path());
        let base = stopped.filter(|own| own.kind == StepKind::Rebase);
        base.and_then(|own| own.other.clone()).or_else(|| self.file().branch.clone())
    }

    /// Adds the colors of the versions to the rows of the file, and replaces the marks with the names.
    /// A line with a cursor, a selection or a match of a search stays as it is in the text.
    pub(super) fn show_conflicts(&self, file: &File, rows: &mut [Row]) {
        if file.conflicts.is_empty() || file.is_listing() {
            return;
        }
        let is_touched = |row: &&Row| {
            !(row.cursors.is_empty()
                && row.selected.is_empty()
                && row.found.is_empty()
                && row.labels.is_empty())
        };
        let touched: Vec<usize> = rows.iter().filter(is_touched).map(|row| row.line).collect();
        for row in rows.iter_mut().filter(|row| !row.is_block) {
            let Some((own, spot)) = file.conflicts.around(row.line - 1) else { continue };
            let name = match spot {
                Spot::Line(version) => {
                    row.version = Some(version);
                    continue;
                }
                Spot::Old => {
                    row.is_dimmed = true;
                    continue;
                }
                Spot::Marks(version) => {
                    row.version = version;
                    version.map_or_default(|version| self.name_of_version(own, version))
                }
            };
            if !touched.contains(&row.line) {
                let view = &file.view;
                // The name keeps its place after the marks. In a wrapped line, it is in the first row.
                let name = if row.start == 0 { format!("{:8}{name}", "") } else { String::new() };
                let own = visible(&name, &(view.left..view.left + view.cells));
                let own = own.map(|(cell, text)| Part { cell, text, kind: Some(Kind::Comment) });
                (row.parts, row.swatches) = (own.into_iter().collect(), Vec::new());
            }
        }
    }
}
