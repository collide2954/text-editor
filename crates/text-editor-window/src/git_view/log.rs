//! The lines of the `*git log*` buffer, with the commits of a branch.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use text_editor_interface::text::plain_name;
use text_editor_protocol::{Commit, Log};

use super::lines::{Words, of_commits, pieces, text};
use crate::listing::{Piece, Tone, date};
use crate::screen::{Fringe, Row, View, cut, length};

/// The width of a date, such as `Jan 15 08:00`.
const DATE: usize = 12;

/// The space before each column on the right.
const SPACE: usize = 2;

/// The longest name of an author that is not cut.
const LONGEST_AUTHOR: usize = 20;

/// The room that the titles keep. In a smaller window, the columns on the right are left out.
const ROOM: usize = 50;

/// The line above the commits.
const HEAD: usize = 1;

/// The commits of a branch in the `*git log*` buffer.
#[derive(Clone, Debug)]
pub struct Commits {
    log: Log,
    lines: Vec<Words>,
    /// The width of the column with the authors.
    author: usize,
    /// The time when the commits have arrived, which decides about the form of the dates.
    now: i64,
}

impl Commits {
    pub fn new(log: Log) -> Self {
        let branch = log.branch.as_deref().map_or_else(|| "HEAD".into(), plain_name);
        let mut lines = vec![vec![(format!("Commits of {branch}"), Tone::Head)]];
        lines.extend(of_commits(&log.commits));
        if log.has_more {
            lines.push(vec![("+ shows more commits".into(), Tone::Quiet)]);
        }
        let authors = log.commits.iter().map(|commit| length(&plain_name(&commit.author)));
        let author = authors.max().unwrap_or_default().min(LONGEST_AUTHOR);
        Self { log, lines, author, now: Timestamp::now().as_second() }
    }

    pub const fn log(&self) -> &Log {
        &self.log
    }

    pub fn text(&self) -> String {
        self.lines.iter().map(|words| text(words)).collect::<Vec<_>>().join("\n")
    }

    /// Returns the commit at a line.
    pub fn commit(&self, line: usize) -> Option<&Commit> {
        self.log.commits.get(line.checked_sub(HEAD)?)
    }

    /// Returns the line of the commit with this hash.
    pub fn find(&self, id: &str) -> Option<usize> {
        self.log.commits.iter().position(|commit| commit.id == id).map(|index| index + HEAD)
    }

    /// Returns the line of the next commit, or of the one before it.
    pub fn next(&self, line: usize, is_down: bool) -> Option<usize> {
        let next = if is_down { line + 1 } else { line.checked_sub(1)? };
        self.commit(next).map(|_| next)
    }

    /// Returns the widths of the columns with the author and the date. They are 0 for a column that
    /// does not fit.
    const fn columns(&self, width: usize) -> (usize, usize) {
        let date = ROOM + SPACE + DATE;
        if width >= date + SPACE + self.author {
            (self.author + SPACE, DATE + SPACE)
        } else if width >= date {
            (0, DATE + SPACE)
        } else {
            (0, 0)
        }
    }

    /// Returns the room for the lines in a window of this width.
    pub const fn room(&self, width: usize) -> usize {
        let (author, date) = self.columns(width);
        width - author - date
    }

    /// Replaces the parts of the rows with colored pieces, and adds the columns on the right.
    pub fn fill_rows(&self, rows: &mut [Row], view: &View, width: usize) {
        let (author, date_width) = self.columns(width);
        let zone = TimeZone::system();
        for row in rows {
            row.fringe = Fringe { is_cut: row.fringe.is_cut, ..Fringe::default() };
            let Some(words) = self.lines.get(row.line - 1) else { continue };
            // In a title, `#123456` is the number of an issue.
            row.swatches.clear();
            row.show_pieces(pieces(words, &(view.left..view.left + view.cells)));
            let Some(commit) = self.commit(row.line - 1) else { continue };
            let start = self.room(width) + SPACE;
            // The mark at the edge of the window would be next to the date.
            if author + date_width > 0 && std::mem::take(&mut row.fringe.is_cut[1]) {
                let text = "\u{203a}".into();
                row.pieces.push(Piece { cell: self.room(width), text, tone: Tone::Quiet });
            }
            if author > 0 {
                let text = cut(&plain_name(&commit.author), self.author);
                row.pieces.push(Piece { cell: start, text, tone: Tone::Quiet });
            }
            if date_width > 0 {
                let text = date(commit.time, self.now, &zone);
                row.pieces.push(Piece { cell: start + author, text, tone: Tone::Quiet });
            }
        }
    }
}
