//! The diff of a file as Git writes it. It becomes the lines for the window, and a patch with only
//! some of its changes.

use std::collections::BTreeSet;

use text_editor_protocol::{Diff, Hunk, HunkLine, HunkLineKind};

/// The maximum number of characters that the window gets of one line.
const LONGEST_LINE: usize = 2000;

/// The modes of a symbolic link and of a submodule.
const MODES_WITHOUT_LINES: [&str; 2] = ["120000", "160000"];

/// Whether a patch goes from the old version to the new one, or back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Backward,
}

/// The diff of one file in the bytes of Git.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilePatch {
    /// The lines before the first block.
    header: Vec<Vec<u8>>,
    hunks: Vec<RawHunk>,
}

/// The lines of one version in a block. `first` is the number of lines before them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Side {
    first: usize,
    count: usize,
}

impl Side {
    /// Reads a side such as `-1,3`. Without a count, it has one line.
    fn read(text: &str) -> Option<Self> {
        let (start, count) = text.get(1..)?.split_once(',').unwrap_or((text.get(1..)?, "1"));
        let (start, count): (usize, usize) = (start.parse().ok()?, count.parse().ok()?);
        // Git writes the number of the line before it for an empty side.
        Some(Self { first: if count == 0 { start } else { start.checked_sub(1)? }, count })
    }

    fn text(self) -> String {
        let start = self.first + usize::from(self.count > 0);
        format!("{start},{}", self.count)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RawHunk {
    head: Vec<u8>,
    old: Side,
    new: Side,
    lines: Vec<RawLine>,
}

/// A line without its sign and its line break.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RawLine {
    kind: HunkLineKind,
    text: Vec<u8>,
}

/// A line of a new patch.
#[derive(Clone, Debug)]
struct Line<'a> {
    kind: HunkLineKind,
    text: &'a [u8],
    has_break: bool,
}

impl FilePatch {
    /// Reads the diff of one file from the start of some bytes, and returns the bytes after it.
    pub fn read(bytes: &[u8]) -> (Self, &[u8]) {
        let mut rest = bytes;
        let mut patch = Self::default();
        while let Some((line, after)) = next_line(rest) {
            if let Some((old, new)) = sides(line) {
                let hunk;
                (hunk, rest) = RawHunk::read(line, (old, new), after);
                patch.hunks.push(hunk);
            } else if !patch.header.is_empty() && line.starts_with(b"diff --") {
                break;
            } else {
                patch.header.push(line.to_vec());
                rest = after;
            }
        }
        (patch, rest)
    }

    /// Returns the modes in the header, such as `100644`.
    fn modes(&self) -> Vec<&str> {
        let lines = self.header.iter().filter_map(|line| str::from_utf8(line).ok());
        let is_mode = |line: &&str| line.contains("mode ") || line.starts_with("index ");
        lines.filter(is_mode).filter_map(|line| line.rsplit(' ').next()).collect()
    }

    /// Returns the mode after some words in the header.
    fn mode_after(&self, words: &str) -> Option<&str> {
        let mut lines = self.header.iter().filter_map(|line| str::from_utf8(line).ok());
        lines.find_map(|line| line.strip_prefix(words))
    }

    /// Whether a part of the lines can make a patch.
    pub fn is_divisible(&self) -> bool {
        let has_lines = |mode: &&str| !MODES_WITHOUT_LINES.contains(mode);
        !self.hunks.is_empty() && !self.is_combined() && self.modes().iter().all(has_lines)
    }

    /// Whether the diff compares a file with both sides of a merge. All of its lines are in the header.
    fn is_combined(&self) -> bool {
        self.header.first().is_some_and(|line| !line.starts_with(b"diff --git "))
    }

    /// Returns the lines for the window.
    pub fn diff(&self) -> Diff {
        let mut notes = Vec::new();
        let modes = self.mode_after("old mode ").zip(self.mode_after("new mode "));
        notes.extend(modes.map(|(old, new)| format!("The mode changes from {old} to {new}")));
        let has = |start: &[u8]| self.header.iter().any(|line| line.starts_with(start));
        if has(b"Binary files ") {
            notes.push("A binary file".into());
        } else if self.hunks.is_empty() && has(b"similarity index 100%") {
            notes.push("The content is the same".into());
        } else if self.hunks.is_empty() && (has(b"new file") || has(b"deleted file")) {
            notes.push("An empty file".into());
        }
        if self.is_combined() {
            return Diff { notes, hunks: combined(&self.header), is_divisible: false };
        }
        let lines = || self.hunks.iter().flat_map(|hunk| &hunk.lines);
        let mut lines = lines().filter(|line| line.kind != HunkLineKind::Note);
        let has_windows_ends = lines.all(|line| line.text.ends_with(b"\r"));
        let hunk = |hunk: &RawHunk| Hunk {
            head: shown(&hunk.head, true),
            start: hunk.new.first + 1,
            lines: hunk.lines.iter().map(|line| line.shown(has_windows_ends)).collect(),
        };
        let hunks = self.hunks.iter().map(hunk).collect();
        Diff { notes, hunks, is_divisible: self.is_divisible() }
    }

    /// Returns the indexes of all lines.
    pub fn all(&self) -> BTreeSet<usize> {
        (0..self.hunks.iter().map(|hunk| hunk.lines.len()).sum()).collect()
    }

    /// Whether these indexes contain every changed line.
    pub fn is_whole(&self, chosen: &BTreeSet<usize>) -> bool {
        let lines = self.hunks.iter().flat_map(|hunk| &hunk.lines).enumerate();
        lines.filter(|(_, line)| line.kind.is_change()).all(|(index, _)| chosen.contains(&index))
    }

    /// Returns a patch with only the chosen lines, or `None` if none of them is a change. The
    /// version at the start of `direction` has to have the other lines of the diff already.
    pub fn part(
        &self,
        path: &str,
        chosen: &BTreeSet<usize>,
        direction: Direction,
    ) -> Option<Vec<u8>> {
        let mut part = self.head_of_part(path, direction);
        let start = part.len();
        let mut index = 0;
        // The number of lines by which the patch has moved the lines after it.
        let mut shift = 0;
        for hunk in &self.hunks {
            let lines = hunk.part(index, chosen, direction);
            index += hunk.lines.len();
            if !lines.iter().any(|line| line.kind.is_change()) {
                continue;
            }
            let count = |other| lines.iter().filter(|line| line.kind != other).count();
            let (old, new) = (count(HunkLineKind::New), count(HunkLineKind::Old));
            let (old_first, new_first) = match direction {
                Direction::Forward => (hunk.old.first, hunk.old.first.saturating_add_signed(shift)),
                Direction::Backward => {
                    (hunk.new.first.saturating_add_signed(shift), hunk.new.first)
                }
            };
            shift += match direction {
                Direction::Forward => new.cast_signed() - old.cast_signed(),
                Direction::Backward => old.cast_signed() - new.cast_signed(),
            };
            let old = Side { first: old_first, count: old }.text();
            let new = Side { first: new_first, count: new }.text();
            part.extend(format!("@@ -{old} +{new} @@\n").into_bytes());
            for line in lines {
                line.write(&mut part);
            }
        }
        (part.len() > start).then_some(part)
    }

    /// Returns the header of a patch for a part of the lines. The file stays in place, unless the
    /// version at the start of `direction` does not have it.
    fn head_of_part(&self, path: &str, direction: Direction) -> Vec<u8> {
        let (from, to) = (quoted("a/", path), quoted("b/", path));
        let words = match direction {
            Direction::Forward => "new file mode ",
            Direction::Backward => "deleted file mode ",
        };
        let mode = self.mode_after(words).map(|mode| format!("{words}{mode}\n"));
        let nothing = || "/dev/null".to_owned();
        // Git ends a name with spaces with a tab, because a time could follow it.
        let ended =
            |name: &str| if name.contains(' ') { format!("{name}\t") } else { name.to_owned() };
        let (old, new) = match (&mode, direction) {
            (None, _) => (ended(&from), ended(&to)),
            (Some(_), Direction::Forward) => (nothing(), ended(&to)),
            (Some(_), Direction::Backward) => (ended(&from), nothing()),
        };
        let mode = mode.unwrap_or_default();
        format!("diff --git {from} {to}\n{mode}--- {old}\n+++ {new}\n").into_bytes()
    }
}

impl RawHunk {
    /// Reads the lines of a block after its first one, and returns the bytes after it.
    fn read<'a>(head: &[u8], (old, new): (Side, Side), bytes: &'a [u8]) -> (Self, &'a [u8]) {
        let mut hunk = Self { head: head.to_vec(), old, new, lines: Vec::new() };
        let (mut old, mut new) = (old.count, new.count);
        let mut rest = bytes;
        while let Some((line, after)) = next_line(rest) {
            let kind = match line.first() {
                Some(b'\\') => HunkLineKind::Note,
                _ if old == 0 && new == 0 => break,
                Some(b'+') => HunkLineKind::New,
                Some(b'-') => HunkLineKind::Old,
                _ => HunkLineKind::Kept,
            };
            old = old
                .saturating_sub((kind == HunkLineKind::Old || kind == HunkLineKind::Kept).into());
            new = new
                .saturating_sub((kind == HunkLineKind::New || kind == HunkLineKind::Kept).into());
            hunk.lines.push(RawLine { kind, text: line.get(1..).unwrap_or_default().to_vec() });
            rest = after;
        }
        (hunk, rest)
    }

    /// Returns the lines of a patch with the chosen changes. `start` is the index of the first line.
    ///
    /// A chosen new line takes the place of the chosen old lines in the same change. In the order of
    /// the diff, it would come after the old lines that stay, so that the first of two changed lines
    /// could not go alone.
    fn part(&self, start: usize, chosen: &BTreeSet<usize>, direction: Direction) -> Vec<Line<'_>> {
        // The version at the start of the patch has the lines of one kind also without the change.
        let (there, missing) = match direction {
            Direction::Forward => (HunkLineKind::Old, HunkLineKind::New),
            Direction::Backward => (HunkLineKind::New, HunkLineKind::Old),
        };
        let mut lines: Vec<(bool, Line<'_>)> = Vec::new();
        for (index, line) in (start..).zip(&self.lines) {
            if line.kind != HunkLineKind::Note {
                let line = Line { kind: line.kind, text: &line.text, has_break: true };
                lines.push((chosen.contains(&index), line));
            } else if let Some((_, last)) = lines.last_mut() {
                last.has_break = false;
            }
        }
        let mut part = Vec::new();
        let is_change = |(_, line): &(bool, Line<'_>)| line.kind.is_change();
        for block in lines.chunk_by(|one, other| is_change(one) == is_change(other)) {
            let mut olds = block.iter().filter(|(_, line)| line.kind != missing);
            let news = block.iter().filter(|(is_chosen, line)| *is_chosen && line.kind == missing);
            let news = news.map(|(_, line)| line.clone());
            let own = block.iter().filter(|(_, line)| line.kind == there).enumerate();
            let last = own.filter(|(_, (is_chosen, _))| *is_chosen).map(|(at, _)| at).last();
            // Without a chosen old line, the order is the one of the diff.
            let count = last.map_or_else(
                || if direction == Direction::Forward { olds.clone().count() } else { 0 },
                |last| last + 1,
            );
            part.extend(olds.by_ref().take(count).map(stays_or_goes));
            part.extend(news);
            part.extend(olds.map(stays_or_goes));
        }
        with_breaks(part, there, missing)
    }
}

/// Returns a line that the start version has. It stays if the user has not chosen it.
fn stays_or_goes<'a>((is_chosen, line): &(bool, Line<'a>)) -> Line<'a> {
    let kind = if *is_chosen { line.kind } else { HunkLineKind::Kept };
    Line { kind, ..line.clone() }
}

/// Adds the line break that a line needs as soon as another one follows it in the version at the end
/// of the patch. `there` and `missing` are the kinds of the lines that only the start or only the end
/// has.
fn with_breaks(lines: Vec<Line<'_>>, there: HunkLineKind, missing: HunkLineKind) -> Vec<Line<'_>> {
    let last = lines.iter().rposition(|line| line.kind != there);
    let mut whole = Vec::new();
    for (index, line) in lines.into_iter().enumerate() {
        let is_followed = last.is_some_and(|last| index < last);
        if line.has_break || !is_followed || line.kind == there {
            whole.push(line);
        } else if line.kind == missing {
            whole.push(Line { has_break: true, ..line });
        } else {
            whole.push(Line { kind: there, ..line });
            whole.push(Line { kind: missing, has_break: true, ..line });
        }
    }
    whole
}

impl Line<'_> {
    fn write(&self, patch: &mut Vec<u8>) {
        patch.push(sign(self.kind));
        patch.extend(self.text);
        patch.push(b'\n');
        if !self.has_break {
            patch.extend(b"\\ No newline at end of file\n");
        }
    }
}

impl RawLine {
    fn shown(&self, has_windows_ends: bool) -> HunkLine {
        let is_note = self.kind == HunkLineKind::Note;
        let line = [&[sign(self.kind)], &self.text[..]].concat();
        HunkLine { kind: self.kind, text: shown(&line, has_windows_ends || is_note) }
    }
}

const fn sign(kind: HunkLineKind) -> u8 {
    match kind {
        HunkLineKind::Old => b'-',
        HunkLineKind::New => b'+',
        HunkLineKind::Kept => b' ',
        HunkLineKind::Note => b'\\',
    }
}

/// Returns a line as text. A `\r` before its line break is left out, or else shown as Git does.
fn shown(line: &[u8], leaves_out: bool) -> String {
    let (line, end) = match line.strip_suffix(b"\r") {
        Some(line) => (line, if leaves_out { "" } else { "^M" }),
        None => (line, ""),
    };
    let text = String::from_utf8_lossy(line);
    match text.char_indices().nth(LONGEST_LINE) {
        Some((end, _)) => format!("{}\u{2026}", &text[..end]),
        None => format!("{text}{end}"),
    }
}

/// Returns the blocks of a combined diff, which compares a file with both sides of a merge. Each line
/// starts with one sign for each side.
fn combined(lines: &[Vec<u8>]) -> Vec<Hunk> {
    let mut hunks: Vec<Hunk> = Vec::new();
    for line in lines {
        if line.starts_with(b"@@@") {
            let text = shown(line, true);
            let new = text.split(' ').find(|word| word.starts_with('+')).and_then(Side::read);
            let start = new.map_or(1, |side| side.first + 1);
            hunks.push(Hunk { head: text, start, lines: Vec::new() });
        } else if let Some(hunk) = hunks.last_mut() {
            let signs = line.get(..2).unwrap_or_default();
            let kind = match signs {
                [b'\\', ..] => HunkLineKind::Note,
                _ if signs.contains(&b'+') => HunkLineKind::New,
                _ if signs.contains(&b'-') => HunkLineKind::Old,
                _ => HunkLineKind::Kept,
            };
            hunk.lines.push(HunkLine { kind, text: shown(line, true) });
        }
    }
    hunks
}

/// Returns the old and the new side from the first line of a block.
fn sides(line: &[u8]) -> Option<(Side, Side)> {
    let end = line.strip_prefix(b"@@ ")?.windows(3).position(|part| part == b" @@")?;
    let (old, new) = str::from_utf8(line.get(3..3 + end)?).ok()?.split_once(' ')?;
    Side::read(old).zip(Side::read(new))
}

/// Returns the first line without its line break, and the bytes after it.
fn next_line(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    if bytes.is_empty() {
        return None;
    }
    let end = bytes.iter().position(|byte| *byte == b'\n').unwrap_or(bytes.len());
    Some((&bytes[..end], bytes.get(end + 1..).unwrap_or_default()))
}

/// Returns a name with a prefix as in the header of a diff. With `core.quotePath=false`, Git puts
/// only a name with a quote, a backslash or a control character into quotes.
pub fn quoted(prefix: &str, name: &str) -> String {
    let is_special = |character: char| character.is_ascii_control() || "\"\\".contains(character);
    if !name.contains(is_special) {
        return format!("{prefix}{name}");
    }
    let mut text = format!("\"{prefix}");
    for character in name.chars() {
        match character {
            '"' | '\\' => text.extend(['\\', character]),
            '\u{7}' => text.push_str("\\a"),
            '\u{8}' => text.push_str("\\b"),
            '\t' => text.push_str("\\t"),
            '\n' => text.push_str("\\n"),
            '\u{b}' => text.push_str("\\v"),
            '\u{c}' => text.push_str("\\f"),
            '\r' => text.push_str("\\r"),
            _ if is_special(character) => {
                text.extend(format!("\\{:03o}", u32::from(character)).chars());
            }
            _ => text.push(character),
        }
    }
    text.push('"');
    text
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use proptest::prelude::*;

    use super::*;

    /// Runs Git in a folder without a repository. Git for Windows changes line ends by default.
    fn git(folder: &Path, arguments: &[&str], input: &[u8]) -> Vec<u8> {
        let mut git = Command::new("git");
        git.arg("-C").arg(folder).args(["-c", "core.autocrlf=false"]).args(arguments);
        git.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut git = git.spawn().unwrap();
        git.stdin.take().unwrap().write_all(input).unwrap();
        git.wait_with_output().unwrap().stdout
    }

    fn diff(old: &str, new: &str) -> Vec<u8> {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("a"), old).unwrap();
        fs::write(folder.path().join("b"), new).unwrap();
        git(folder.path(), &["diff", "--no-index", "-U3", "a", "b"], b"")
    }

    fn patch(old: &str, new: &str) -> FilePatch {
        FilePatch::read(&diff(old, new)).0
    }

    /// The text after the chosen lines have been applied to the version at the start.
    fn applied(
        patch: &FilePatch,
        text: &str,
        chosen: &BTreeSet<usize>,
        direction: Direction,
    ) -> String {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a b");
        fs::write(&file, text).unwrap();
        if let Some(part) = patch.part("a b", chosen, direction) {
            let back = if direction == Direction::Backward { "--reverse" } else { "--no-reverse" };
            git(folder.path(), &["apply", "--whitespace=nowarn", back, "-"], &part);
            assert_ne!(
                fs::read_to_string(&file).unwrap(),
                text,
                "{}",
                String::from_utf8_lossy(&part)
            );
        }
        fs::read_to_string(&file).unwrap()
    }

    /// The same text without Git. A line without a break gets one if another line follows it.
    fn expected(
        patch: &FilePatch,
        text: &str,
        chosen: &BTreeSet<usize>,
        direction: Direction,
    ) -> String {
        let mut rest = text.split_inclusive('\n').map(str::to_owned);
        let mut lines: Vec<String> = Vec::new();
        let (mut at, mut index) = (0, 0);
        for hunk in &patch.hunks {
            let is_forward = direction == Direction::Forward;
            let side = if is_forward { hunk.old } else { hunk.new };
            lines.extend(rest.by_ref().take(side.first - at));
            at = side.first + side.count;
            // The place for the chosen lines that the text does not have yet.
            let mut place = None;
            let mut waiting = Vec::new();
            for (number, line) in hunk.lines.iter().enumerate() {
                let is_chosen = chosen.contains(&index);
                index += 1;
                let is_there = match line.kind {
                    HunkLineKind::Note => continue,
                    HunkLineKind::Kept => {
                        let end = place.take().unwrap_or(lines.len());
                        lines.splice(end..end, std::mem::take(&mut waiting));
                        lines.push(rest.next().unwrap());
                        continue;
                    }
                    HunkLineKind::Old => is_forward,
                    HunkLineKind::New => !is_forward,
                };
                let note = hunk.lines.get(number + 1);
                let has_break = note.is_none_or(|note| note.kind != HunkLineKind::Note);
                let own = String::from_utf8(line.text.clone()).unwrap();
                match (is_there, is_chosen) {
                    (true, true) => {
                        rest.next().unwrap();
                        place = Some(lines.len());
                    }
                    (true, false) => {
                        if !is_forward && place.is_none() {
                            place = Some(lines.len());
                        }
                        lines.push(rest.next().unwrap());
                    }
                    (false, true) => waiting.push(if has_break { own + "\n" } else { own }),
                    (false, false) => {}
                }
            }
            let end = place.unwrap_or(lines.len());
            lines.splice(end..end, waiting);
        }
        lines.extend(rest);
        let last = lines.len().saturating_sub(1);
        for line in &mut lines[..last] {
            if !line.ends_with('\n') {
                line.push('\n');
            }
        }
        lines.concat()
    }

    fn text() -> impl Strategy<Value = String> {
        let line =
            prop_oneof![Just("a"), Just("b"), Just("c"), Just("a\r"), Just(""), Just("--- d")];
        (proptest::collection::vec(line, 0..14), any::<bool>()).prop_map(|(lines, has_end)| {
            let text = lines.join("\n");
            if has_end && !lines.is_empty() { text + "\n" } else { text }
        })
    }

    #[test]
    fn a_part_of_the_lines_applies_in_both_directions() {
        proptest!(ProptestConfig::with_cases(150), |(old in text(), new in text(), bits: u64)| {
            let patch = patch(&old, &new);
            let count = patch.hunks.iter().map(|hunk| hunk.lines.len()).sum();
            let chosen: BTreeSet<_> = (0..count).filter(|index| bits >> (index % 64) & 1 == 1).collect();
            for (direction, start) in [(Direction::Forward, &old), (Direction::Backward, &new)] {
                let expected = expected(&patch, start, &chosen, direction);
                // Only the missing line break can make a chosen change without an effect.
                if expected != *start {
                    prop_assert_eq!(applied(&patch, start, &chosen, direction), expected);
                }
            }
            let all: BTreeSet<_> = (0..count).collect();
            prop_assert!(patch.is_whole(&all));
            if old != new {
                prop_assert_eq!(&applied(&patch, &old, &all, Direction::Forward), &new);
                prop_assert_eq!(&applied(&patch, &new, &all, Direction::Backward), &old);
            }
        });
    }

    #[test]
    fn a_new_line_takes_the_place_of_its_old_line() {
        let (old, new) = ("1\n2\n3\n", "one\ntwo\nthree\n");
        let patch = patch(old, new);
        for (chosen, forward, backward) in [
            ([0, 3], "one\n2\n3\n", "1\ntwo\nthree\n"),
            ([1, 4], "1\ntwo\n3\n", "one\n2\nthree\n"),
            ([2, 5], "1\n2\nthree\n", "one\ntwo\n3\n"),
        ] {
            let chosen = chosen.into();
            assert_eq!(applied(&patch, old, &chosen, Direction::Forward), forward);
            assert_eq!(applied(&patch, new, &chosen, Direction::Backward), backward);
        }
        assert_eq!(applied(&patch, old, &[4].into(), Direction::Forward), "1\n2\n3\ntwo\n");
        assert_eq!(applied(&patch, new, &[1].into(), Direction::Backward), "2\none\ntwo\nthree\n");
    }

    fn lines(patch: &FilePatch) -> Vec<String> {
        patch
            .diff()
            .hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .map(|line| line.text.clone())
            .collect()
    }

    #[test]
    fn the_window_gets_the_lines_with_their_signs() {
        let patch = patch("one\ntwo\n", "one\nTWO");
        let shown = patch.diff();
        assert_eq!((shown.hunks.len(), shown.hunks[0].start), (1, 1));
        assert!(shown.is_divisible && shown.notes.is_empty());
        let expected = [" one", "-two", "+TWO", "\\ No newline at end of file"];
        assert_eq!(lines(&patch), expected);
    }

    #[test]
    fn a_line_end_of_windows_shows_only_beside_another_one() {
        assert_eq!(lines(&patch("a\r\nb\r\n", "a\r\nc\r\n")), [" a", "-b", "+c"]);
        assert_eq!(lines(&patch("a\nb\n", "a\nb\r\n")), [" a", "-b", "+b^M"]);
        let long = "x".repeat(LONGEST_LINE + 5);
        assert_eq!(lines(&patch("", &long))[0].chars().count(), LONGEST_LINE + 1);
    }

    #[test]
    fn the_first_lines_of_a_diff_name_the_other_changes() {
        let mode = b"diff --git a/x b/x\nold mode 100644\nnew mode 100755\ndiff --git a/y b/y\n";
        let (patch, rest) = FilePatch::read(mode);
        assert_eq!(patch.diff().notes, ["The mode changes from 100644 to 100755"]);
        assert!(!patch.is_divisible());
        assert_eq!(rest, b"diff --git a/y b/y\n");
        let link = b"diff --git a/x b/x\nnew file mode 120000\n--- /dev/null\n+++ b/x\n@@ -0,0 +1 @@\n+y\n";
        let patch = FilePatch::read(link).0;
        assert_eq!(lines(&patch), ["+y"]);
        assert!(!patch.is_divisible());
        let both =
            b"diff --cc x\nindex 1,2..0\n--- a/x\n+++ b/x\n@@@ -1,1 -1,1 +1,2 @@@\n  a\n++b\n +c\n";
        let patch = FilePatch::read(both).0;
        assert_eq!(lines(&patch), ["  a", "++b", " +c"]);
        assert_eq!((patch.is_divisible(), patch.diff().hunks[0].start), (false, 1));
    }

    #[test]
    fn a_name_in_a_header_is_quoted_as_by_git() {
        assert_eq!(quoted("a/", "ü b.txt"), "a/ü b.txt");
        assert_eq!(quoted("a/", "a\tb\\\"\u{1}"), r#""a/a\tb\\\"\001""#);
    }
}
