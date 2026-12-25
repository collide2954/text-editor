use text_editor_protocol::{CellResult, ResultKind};
use text_editor_text::{Change, Side, Text};

/// How a row of a result looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Fresh,
    /// The result is old, or the row says something about the run.
    Quiet,
    Error,
}

/// What the cells of a file have given, in the order of the text.
#[derive(Clone, Debug, Default)]
pub struct Results(Vec<CellResult>);

impl Results {
    pub fn new(mut results: Vec<CellResult>) -> Self {
        results.sort_by_key(|result| result.position);
        Self(results)
    }

    pub fn follow(&mut self, change: &Change) {
        for result in &mut self.0 {
            result.position = change.map(result.position, Side::After);
        }
    }

    /// Whether a cell runs or waits.
    pub fn runs(&self) -> bool {
        self.0.iter().any(|result| result.runs)
    }

    /// The text and the look of a row below a line. The first row is number zero.
    pub fn row(&self, text: &Text, line: usize, row: usize) -> Option<(&str, Tone)> {
        let here = self.0.iter().filter(|result| text.place(result.position).line == line);
        let mut lines = here.flat_map(|result| result.lines.iter().map(move |line| (result, line)));
        let (result, line) = lines.nth(row)?;
        let tone = match line.kind {
            _ if result.is_old => Tone::Quiet,
            ResultKind::Output => Tone::Fresh,
            ResultKind::Error => Tone::Error,
            ResultKind::Note => Tone::Quiet,
        };
        Some((&line.text, tone))
    }

    pub fn heights(&self, text: &Text) -> Heights {
        let height = |result: &CellResult| (text.place(result.position).line, result.lines.len());
        Heights(self.0.iter().map(height).collect())
    }
}

/// How many rows stand below some lines of a text, in the order of the lines.
///
/// All rows have a number, from zero at the first line of the text on.
#[derive(Clone, Debug, Default)]
pub struct Heights(Vec<(usize, usize)>);

impl Heights {
    /// The row of a line.
    pub fn row(&self, line: usize) -> usize {
        let above = self.0.iter().take_while(|(place, _)| *place < line);
        line + above.map(|(_, height)| height).sum::<usize>()
    }

    /// The line of a row, and how far below this line the row is.
    pub fn line(&self, row: usize) -> (usize, usize) {
        let mut above = 0;
        for &(line, height) in &self.0 {
            if row <= line + above {
                break;
            }
            if row <= line + above + height {
                return (line, row - line - above);
            }
            above += height;
        }
        (row - above, 0)
    }

    /// The rows below a line.
    pub fn below(&self, line: usize) -> usize {
        self.0.iter().filter(|(place, _)| *place == line).map(|(_, height)| height).sum()
    }

    /// The number of rows of a text with this many lines.
    pub fn count(&self, lines: usize) -> usize {
        self.row(lines)
    }

    /// The end of the next result from a line on, which can have no rows.
    pub fn next_end(&self, line: usize) -> Option<usize> {
        let (line, _) = self.0.iter().find(|(place, _)| *place >= line)?;
        Some(self.row(line + 1))
    }
}
