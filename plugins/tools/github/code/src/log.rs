//! The log of a CI job.

use text_editor_interface::Tone;
use text_editor_interface::text::plain;

/// The maximum number of lines. The end of a longer log has the result.
const MOST_LINES: usize = 50_000;
/// The last message of each step that fails. It does not contain the reason.
const EXIT: &str = "Process completed with exit code";

/// The lines of a log without the marks and times of GitHub.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Log {
    pub lines: Vec<(String, Tone)>,
    /// The indexes of the lines with an error, in ascending order.
    pub errors: Vec<usize>,
    /// Whether the start is missing.
    pub is_cut: bool,
}

impl Log {
    pub fn read(text: &str) -> Self {
        let count = text.lines().count();
        let mut log = Self { is_cut: count > MOST_LINES, ..Self::default() };
        let mut guesses = Vec::new();
        let mut exits = Vec::new();
        for line in text.lines().skip(count.saturating_sub(MOST_LINES)) {
            let line = without_colors(without_time(line.trim_start_matches('\u{feff}')));
            let (text, tone) = match line.strip_prefix("##[").and_then(|rest| rest.split_once(']'))
            {
                Some(("endgroup", _)) => continue,
                Some(("error", text)) => (text, Tone::Wrong),
                Some(("group" | "section", text)) => (text, Tone::Head),
                Some(("command" | "debug", text)) => (text, Tone::Quiet),
                Some(("warning" | "notice", text)) => (text, Tone::New),
                _ => (&*line, Tone::Plain),
            };
            let index = log.lines.len();
            if tone == Tone::Wrong && text.starts_with(EXIT) {
                exits.push(index);
            } else if tone == Tone::Wrong {
                log.errors.push(index);
            } else if tone == Tone::Plain && looks_wrong(text) {
                guesses.push(index);
            }
            log.lines.push((plain(&text.replace('\t', "    ")).replace('\n', " "), tone));
        }
        // Most programs print their errors without the mark of GitHub.
        if log.errors.is_empty() {
            log.errors = guesses;
        }
        if log.errors.is_empty() {
            log.errors = exits;
        }
        log
    }
}

/// Whether a line of a program looks like an error, such as `error[E0308]: mismatched types`.
fn looks_wrong(text: &str) -> bool {
    let text = text.trim_start();
    let starts =
        ["error:", "error[", "Error:", "ERROR", "FAILED", "FAIL ", "fatal:", "panic:", "E   "];
    starts.iter().any(|start| text.starts_with(start))
        || text.contains(": error:")
        || text.contains(": error ")
        || text.contains("panicked at")
        || text.ends_with("... FAILED")
}

/// Removes the time at the start of a line, such as `2026-12-26T21:12:26.1234567Z `.
fn without_time(line: &str) -> &str {
    let is_time = |text: &str| {
        text.len() >= 20
            && text.ends_with('Z')
            && text.as_bytes()[4] == b'-'
            && text.as_bytes()[10] == b'T'
    };
    match line.split_once(' ') {
        Some((time, rest)) if time.is_ascii() && is_time(time) => rest,
        None if line.is_ascii() && is_time(line) => "",
        _ => line,
    }
}

/// Removes the escape sequences for colors, such as `ESC [ 1 ; 31 m`.
fn without_colors(line: &str) -> String {
    let mut kept = String::with_capacity(line.len());
    let mut letters = line.chars();
    while let Some(letter) = letters.next() {
        if letter != '\u{1b}' {
            kept.push(letter);
        } else if letters.as_str().starts_with('[') {
            letters.next();
            // The last character of a sequence is a letter or a similar sign.
            letters.find(|letter| ('@'..='~').contains(letter));
        }
    }
    kept
}
