use std::ops::Range;

use text_editor_interface::path;
use unicode_width::UnicodeWidthChar;

use crate::{Manifest, Project, System, project};

/// An error or a warning of Pixi about a manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The bytes in the text. A finding without a place has an empty range at the start.
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
    /// The suggestion of Pixi.
    pub help: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// A message of Pixi with its labels.
#[derive(Debug, Default)]
struct Message {
    is_warning: bool,
    text: String,
    help: Option<String>,
    snippets: Vec<Snippet>,
}

/// The lines around the labels of a message.
#[derive(Debug)]
struct Snippet {
    file: String,
    lines: Vec<(usize, String)>,
    labels: Vec<Label>,
}

/// The first and the last place of a label, in lines and columns from 1.
#[derive(Debug)]
struct Label {
    from: (usize, usize),
    to: (usize, usize),
    text: String,
}

impl Project {
    /// Checks a manifest of the project with Pixi. The file must be saved, and `text` is its text.
    /// Pixi stops at the first error.
    pub async fn check(
        &self,
        file: &str,
        text: &str,
        system: &impl System,
    ) -> Result<Vec<Finding>, String> {
        // From the folder of a package, Pixi also checks the manifest of the package.
        let folder = path::parent(file).unwrap_or(self.folder());
        // This command neither solves nor installs anything.
        let output = system.run(&project::call(folder, &["task", "list", "--json"])).await?;
        let mut findings = read(&output.errors, file, text);
        if !output.is_success && findings.is_empty() {
            let message = project::failure(&output);
            findings.push(Finding { range: 0..0, severity: Severity::Error, message, help: None });
        }
        // Pixi shows no place for some syntax errors.
        for finding in &mut findings {
            if finding.range == (0..0) && finding.severity == Severity::Error {
                finding.range = Manifest::read(file, text).error().unwrap_or(0..0);
            }
        }
        Ok(findings)
    }
}

/// Reads the errors and warnings in the form for screen readers.
pub(crate) fn read(output: &str, file: &str, text: &str) -> Vec<Finding> {
    messages(output).into_iter().flat_map(|message| message.findings(file, text)).collect()
}

impl Message {
    /// Returns a finding for each label of the last snippet. The snippets before it show the context
    /// of an error in another part of the file.
    fn findings(self, file: &str, text: &str) -> Vec<Finding> {
        let severity = if self.is_warning { Severity::Warning } else { Severity::Error };
        let finding =
            |range, message| Finding { range, severity, message, help: self.help.clone() };
        let Some(snippet) = self.snippets.last() else {
            return vec![finding(0..0, self.text.clone())];
        };
        let places = snippet.labels.iter().filter_map(|label| {
            let message = if label.text.is_empty() {
                self.text.clone()
            } else {
                format!("{}: {}", self.text, label.text)
            };
            Some(finding(snippet.range(label, text)?, message))
        });
        let places: Vec<Finding> = places.collect();
        if !places.is_empty() {
            return places;
        }
        // The message is about another file, or the text has changed since.
        let is_other = snippet.file != file && !snippet.file.is_empty();
        let place = if is_other { format!("{}: ", snippet.file) } else { String::new() };
        vec![finding(0..0, format!("{place}{}", self.text))]
    }
}

impl Snippet {
    /// Returns the bytes of a label, if the text still has the same lines.
    fn range(&self, label: &Label, text: &str) -> Option<Range<usize>> {
        let start = self.offset(label.from, text)?;
        let (line, column) = label.to;
        let end = self.offset((line, column + 1), text).unwrap_or(start);
        Some(start..end.max(start))
    }

    /// Returns the byte at a line and a column, which both start at 1.
    fn offset(&self, (line, column): (usize, usize), text: &str) -> Option<usize> {
        let (_, shown) = self.lines.iter().find(|(number, _)| *number == line)?;
        let mut lines = text.split_inclusive('\n');
        let start = lines.by_ref().take(line - 1).map(str::len).sum::<usize>();
        let own = lines.next().unwrap_or_default().trim_end_matches(['\n', '\r']);
        if own != shown.trim_end_matches('\r') {
            return None;
        }
        // A column is one cell of a terminal.
        let mut cells = 1;
        for (index, letter) in own.char_indices() {
            if cells >= column {
                return Some(start + index);
            }
            cells += letter.width().unwrap_or(1);
        }
        Some(start + own.len())
    }
}

/// Splits the output into messages. Each has a line with its severity after its text.
fn messages(output: &str) -> Vec<Message> {
    let mut messages: Vec<Message> = Vec::new();
    let mut text: Vec<&str> = Vec::new();
    // The text of an error can have empty lines, and that of a warning starts after one.
    let mut is_error = false;
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("Error: ") {
            is_error = true;
            text = vec![rest];
            continue;
        }
        if let Some(severity) = line.strip_prefix("    Diagnostic severity: ") {
            let text = std::mem::take(&mut text).join("\n").trim().to_owned();
            messages.push(Message { is_warning: severity != "error", text, ..Message::default() });
            is_error = false;
            continue;
        }
        if is_error {
            text.push(line);
            continue;
        }
        let is_known = messages.last_mut().is_some_and(|message| message.step(line));
        if is_known || line.is_empty() || line.starts_with(" WARN ") {
            text.clear();
        } else {
            text.push(line);
        }
    }
    // Without a line for the severity, the program stopped in the middle of an error.
    if is_error {
        messages.push(Message { text: text.join("\n").trim().to_owned(), ..Message::default() });
    }
    messages
}

impl Message {
    /// Adds a line after the severity, or returns `false` for another line.
    fn step(&mut self, line: &str) -> bool {
        if let Some(cause) = line.strip_prefix("    Caused by: ") {
            self.text = format!("{}: {}", self.text, cause.trim());
        } else if let Some(help) = line.strip_prefix("diagnostic help: ") {
            self.help = Some(help.trim().to_owned());
        } else if let Some(rest) = line.strip_prefix("Begin snippet for ") {
            let file = rest.rsplit_once(" starting at line ").map_or(rest, |(file, _)| file);
            let snippet = Snippet { file: file.to_owned(), lines: Vec::new(), labels: Vec::new() };
            self.snippets.push(snippet);
        } else if let Some(rest) = line.strip_prefix("snippet line ") {
            let line = rest.split_once(':').and_then(|(number, line)| {
                Some((number.parse().ok()?, line.strip_prefix(' ').unwrap_or(line).to_owned()))
            });
            if let Some(snippet) = self.snippets.last_mut() {
                snippet.lines.extend(line);
            }
        } else if let Some(rest) = line.strip_prefix("    label ") {
            if let Some(snippet) = self.snippets.last_mut() {
                snippet.add(rest);
            }
        } else {
            return false;
        }
        true
    }
}

impl Snippet {
    /// Reads a label such as `at line 6, columns 8 to 11: text`. A label over several lines has one
    /// line for its start and one for its end.
    fn add(&mut self, label: &str) {
        let (place, text) = label.split_once(": ").unwrap_or((label, ""));
        let mut numbers = place.split(|letter: char| !letter.is_ascii_digit());
        let mut number = || numbers.by_ref().find_map(|word| word.parse::<usize>().ok());
        let (Some(line), Some(column)) = (number(), number()) else { return };
        let (from, to) = ((line, column), (line, number().unwrap_or(column)));
        if place.starts_with("ending") {
            if let Some(label) = self.labels.last_mut() {
                label.to = to;
            }
        } else if self.lines.iter().any(|(number, _)| *number == line) {
            // A label outside the lines of its snippet has a wrong column.
            self.labels.push(Label { from, to, text: text.to_owned() });
        }
    }
}
