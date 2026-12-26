//! The view with the log of a job or the changes of a pull request.

use text_editor_interface::text::{plain, wrap};
use text_editor_interface::{FromPlugin, Line, Mirror, Piece, Tone, View, ViewId, keys};

use crate::Log;

pub const VIEW: ViewId = ViewId(3);
/// The maximum number of lines of a diff.
const MOST_LINES: usize = 50_000;

const KEYS: [(&str, &str); 4] =
    [("n", "next error or file"), ("p", "previous one"), ("b", "browser"), ("q", "close")];

#[derive(Debug)]
pub struct Sheet {
    name: &'static str,
    status: String,
    /// The address of the page in the browser.
    pub url: String,
    /// The index of a line is the item of its rows.
    lines: Vec<(String, Tone)>,
    /// The indexes of the lines with an error or the name of a file, in ascending order.
    marks: Vec<usize>,
    /// The line for the cursor of a new view.
    start: usize,
    mirror: Mirror,
}

impl Sheet {
    pub fn log(name: &str, url: String, log: Log) -> Self {
        let Log { lines, errors, is_cut } = log;
        let count = match errors.len() {
            0 => String::new(),
            1 => ", 1 error".into(),
            count => format!(", {count} errors"),
        };
        let cut = if is_cut { ", without its start" } else { "" };
        // Without an error, the end of the log has the result.
        let start = errors.first().copied().unwrap_or(lines.len().saturating_sub(1));
        Self {
            name: "*CI log*",
            status: format!("log of {name}{count}{cut}"),
            url,
            lines,
            marks: errors,
            start,
            mirror: Mirror::default(),
        }
    }

    pub fn diff(name: &str, url: String, text: &str) -> Self {
        let mut lines = Vec::new();
        let mut marks = Vec::new();
        let mut is_head = false;
        for line in text.lines().take(MOST_LINES) {
            let is_file = line.starts_with("diff --git ");
            if is_file {
                marks.push(lines.len());
            }
            // `---` and `+++` are a part of the head, and a changed line can start with them too.
            is_head = is_file || is_head && !line.starts_with("@@");
            let tone = match line.as_bytes().first() {
                _ if is_file => Tone::Head,
                _ if is_head => Tone::Quiet,
                Some(b'+') => Tone::New,
                Some(b'-') => Tone::Wrong,
                Some(b'@' | b'\\') => Tone::Quiet,
                _ => Tone::Plain,
            };
            lines.push((plain(&line.replace('\t', "    ")), tone));
        }
        let files = if marks.len() == 1 { "file" } else { "files" };
        let cut = if text.lines().nth(MOST_LINES).is_some() { ", without its end" } else { "" };
        Self {
            name: "*changes*",
            status: format!("changes of {name}, {} {files}{cut}", marks.len()),
            url,
            lines,
            marks,
            start: 0,
            mirror: Mirror::default(),
        }
    }

    pub fn forget(&mut self) {
        self.mirror = Mirror::default();
    }

    /// Returns the messages that show the text in a window with this width.
    pub fn draw(&mut self, width: usize) -> Vec<FromPlugin> {
        let mut lines = keys::lines(&KEYS, width);
        lines.push(Line::default());
        for (item, (text, tone)) in (0_u64..).zip(&self.lines) {
            lines.extend(wrap(text, width.max(20)).into_iter().map(|text| Line {
                pieces: vec![Piece::new(0, text, *tone)],
                item: Some(item),
                strip: None,
            }));
        }
        let view = View {
            id: VIEW,
            name: self.name.into(),
            kind: "github-text".into(),
            status: self.status.clone(),
            is_unfinished: false,
            lines,
            input: None,
        };
        let mut messages = self.mirror.update(view);
        if matches!(&*messages, [FromPlugin::Open(_)]) {
            messages.extend(self.go(self.start));
        }
        messages
    }

    /// Returns the message that moves the cursor to a line.
    fn go(&self, index: usize) -> Option<FromPlugin> {
        let item = u64::try_from(index).ok()?;
        let lines = &self.mirror.view()?.lines;
        let line = lines.iter().position(|line| line.item == Some(item))?;
        Some(FromPlugin::Go { view: VIEW, line: u32::try_from(line).ok()?, cell: 0 })
    }

    /// Returns the message that moves the cursor from a line to the next mark, or to the previous one.
    pub fn step(&self, item: Option<u64>, is_forward: bool) -> Option<FromPlugin> {
        let here = item.and_then(|item| usize::try_from(item).ok());
        let mark = if is_forward {
            self.marks.iter().find(|mark| here.is_none_or(|here| **mark > here))
        } else {
            self.marks.iter().rev().find(|mark| here.is_some_and(|here| **mark < here))
        };
        self.go(*mark?)
    }
}

#[cfg(test)]
mod tests {
    use Tone::{Head, New, Plain, Quiet, Wrong};

    use super::*;

    #[test]
    fn a_text_explains_each_of_its_keys() {
        let mut own = super::super::tests::keys_of("github-text");
        // The editor has this key in each view.
        own.push("q".into());
        let mut keys = KEYS.map(|(key, _)| key);
        own.sort_unstable();
        keys.sort_unstable();
        assert_eq!(own, keys);
    }

    #[test]
    fn a_diff_has_a_tone_for_each_kind_of_line() {
        let text = "diff --git a/x b/x\nindex 1..2\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n one\n--- two\n+++ two\n\\ No newline at end of file\ndiff --git a/y b/y\n";
        let sheet = Sheet::diff("a/b#1", String::new(), text);
        let tones: Vec<_> = sheet.lines.iter().map(|(_, tone)| *tone).collect();
        assert_eq!(tones, [Head, Quiet, Quiet, Quiet, Quiet, Plain, Wrong, New, Quiet, Head]);
        assert_eq!(sheet.marks, [0, 9]);
        assert_eq!(sheet.status, "changes of a/b#1, 2 files");
    }
}
