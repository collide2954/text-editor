//! The merge conflicts in a document. Git writes both versions of the lines between lines with marks.

use std::ops::Range;

use text_editor_text::{Change, Edit, Side, Text};

/// The number of equal characters at the start of a line with marks.
const MARKS: usize = 7;

/// One of the versions in a conflict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    Upper,
    Lower,
}

/// The versions that stay in the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taken {
    One(Version),
    Both,
}

/// The lines with marks around the two versions, counted from 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    start: usize,
    /// The line above the text that both versions come from. Git writes this text only with the setting
    /// `merge.conflictStyle`.
    old: Option<usize>,
    middle: usize,
    end: usize,
}

/// The place of a line in a conflict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// A line with marks. The two outer ones belong to the version beside them.
    Marks(Option<Version>),
    Line(Version),
    Old,
}

/// All conflicts of a document, in their order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conflicts(Vec<Conflict>);

/// Returns the character of the marks at the start of a line, if there are exactly 7 of them.
fn marks(line: &str) -> Option<char> {
    let first = line.chars().next().filter(|first| "<|=>".contains(*first))?;
    let is_end = |next: Option<char>| next.is_none_or(|next| next == ' ' || next == '\r');
    let count = line.chars().take_while(|own| *own == first).count();
    (count == MARKS && is_end(line.chars().nth(MARKS))).then_some(first)
}

/// Returns the name after the marks, which is a branch or a commit.
pub fn name_after(line: &str) -> &str {
    line.get(MARKS..).unwrap_or_default().trim()
}

impl Conflict {
    /// Returns the lines of a version, without the marks.
    fn version(&self, version: Version) -> Range<usize> {
        match (version, self.old) {
            (Version::Upper, old) => self.start + 1..old.unwrap_or(self.middle),
            (Version::Lower, _) => self.middle + 1..self.end,
        }
    }

    /// Returns the line with the name of a version.
    pub const fn name_line(&self, version: Version) -> usize {
        match version {
            Version::Upper => self.start,
            Version::Lower => self.end,
        }
    }

    /// Returns the line for the cursor, which is the first one between the marks.
    pub const fn first_line(&self) -> usize {
        self.start + 1
    }

    fn spot(&self, line: usize) -> Spot {
        let versions = [Version::Upper, Version::Lower];
        if let Some(version) = versions.into_iter().find(|own| self.version(*own).contains(&line)) {
            return Spot::Line(version);
        }
        match line {
            _ if line == self.start => Spot::Marks(Some(Version::Upper)),
            _ if line == self.end => Spot::Marks(Some(Version::Lower)),
            _ if line == self.middle || Some(line) == self.old => Spot::Marks(None),
            _ => Spot::Old,
        }
    }

    /// Returns the change that removes the marks and the lines that do not stay.
    pub fn take(&self, taken: Taken, text: &Text) -> Change {
        let stays = |version| taken == Taken::Both || taken == Taken::One(version);
        let mut edits = Vec::new();
        let mut from = self.start;
        for version in [Version::Upper, Version::Lower].into_iter().filter(|own| stays(*own)) {
            let lines = self.version(version);
            edits.push(from..lines.start);
            from = lines.end;
        }
        edits.push(from..self.end + 1);
        let position =
            |line| if line < text.line_count() { text.line_start(line) } else { text.len() };
        let edits = edits.into_iter().map(|lines| position(lines.start)..position(lines.end));
        Change::new(edits.map(|range| Edit::new(range, "")).collect()).unwrap_or_default()
    }
}

impl Conflicts {
    pub fn find(text: &str) -> Self {
        let mut found = Vec::new();
        if !text.contains("<<<<<<<") {
            return Self(found);
        }
        let mut open: Option<(usize, Option<usize>, Option<usize>)> = None;
        for (number, line) in text.split('\n').enumerate() {
            let Some(mark) = marks(line) else { continue };
            open = match (mark, open) {
                ('<', _) => Some((number, None, None)),
                ('|', Some((start, None, None))) => Some((start, Some(number), None)),
                ('=', Some((start, old, None))) => Some((start, old, Some(number))),
                ('>', Some((start, old, Some(middle)))) => {
                    found.push(Conflict { start, old, middle, end: number });
                    None
                }
                // The marks are not in their order, so this is not a conflict.
                _ => None,
            };
        }
        Self(found)
    }

    /// Shifts the conflicts with a change of the text, or finds them again if the change has reached a
    /// line with marks.
    pub fn follow(&mut self, old: &Text, new: &Text, change: &Change) {
        let mut shifts = Vec::new();
        for edit in change.edits() {
            let lines = |text: &Text, start, end| text.place(start).line..text.place(end).line + 1;
            let before = lines(old, edit.range.start, edit.range.end);
            let start = change.map(edit.range.start, Side::Before);
            let after = lines(new, start, start + edit.text.chars().count());
            let has_marks = |text: &Text, line: usize| {
                let start = text.line_start(line);
                let end = text.line_end(line).min(start + MARKS + 1);
                marks(&text.slice(start..end)).is_some()
            };
            if before.clone().any(|line| has_marks(old, line))
                || after.clone().any(|line| has_marks(new, line))
            {
                *self = Self::find(&new.to_string());
                return;
            }
            shifts.push((before.start, before.len(), after.len()));
        }
        let shift = |line: usize| {
            let above = shifts.iter().filter(|(start, ..)| *start < line);
            above.fold(line, |line, (_, removed, added)| line + added - removed)
        };
        for Conflict { start, old, middle, end } in &mut self.0 {
            for line in [Some(start), old.as_mut(), Some(middle), Some(end)].into_iter().flatten() {
                *line = shift(*line);
            }
        }
    }

    pub const fn len(&self) -> usize {
        self.0.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&Conflict> {
        self.0.get(index)
    }

    /// Returns the index of the first conflict that ends at a line or after it.
    pub fn next(&self, line: usize) -> usize {
        self.0.partition_point(|own| own.end < line)
    }

    /// Returns the conflict around a line, and the place of the line in it.
    pub fn around(&self, line: usize) -> Option<(&Conflict, Spot)> {
        let own = self.0.get(self.next(line)).filter(|own| own.start <= line)?;
        Some((own, own.spot(line)))
    }
}

#[cfg(test)]
mod tests {
    use text_editor_text::Document;

    use super::*;

    const TEXT: &str = "a\n<<<<<<< HEAD\nmine\n=======\ntheirs\nand more\n>>>>>>> topic\nb\n";
    const OLD: &str = "<<<<<<< HEAD\n||||||| 1234567\nold\n=======\nnew\n>>>>>>> topic";

    fn lines(text: &str) -> Vec<[usize; 3]> {
        Conflicts::find(text).0.iter().map(|own| [own.start, own.middle, own.end]).collect()
    }

    fn taken(text: &str, taken: Taken) -> String {
        let conflicts = Conflicts::find(text);
        let mut document = Document::new(Text::from(text));
        let change = conflicts.get(0).unwrap().take(taken, document.text());
        document.change(&change, None);
        document.text().to_string()
    }

    #[test]
    fn a_conflict_has_all_its_marks_in_their_order() {
        assert_eq!(lines(TEXT), [[1, 3, 6]]);
        assert_eq!(lines(&TEXT.replace('\n', "\r\n")), [[1, 3, 6]]);
        assert_eq!(lines(&format!("{TEXT}{TEXT}")), [[1, 3, 6], [9, 11, 14]]);
        assert_eq!(lines(OLD), [[0, 3, 5]]);
        assert_eq!(lines("<<<<<<<\n=======\n>>>>>>>"), [[0, 1, 2]]);
        for text in [
            "Title\n=======\n",
            "<<<<<<< a\n>>>>>>> b\n",
            "<<<<<<<< a\n========\n>>>>>>>> b\n",
            " <<<<<<< a\n =======\n >>>>>>> b\n",
            "<<<<<<<a\n=======\n>>>>>>>b\n",
            "<<<<<<< a\n=======\n=======\n>>>>>>> b\n",
        ] {
            assert_eq!(lines(text), [[0; 3]; 0], "{text}");
        }
        // The first mark has no end, so the conflict starts at the second one.
        assert_eq!(lines("<<<<<<< a\n<<<<<<< b\n=======\n>>>>>>> c\n"), [[1, 2, 3]]);
    }

    #[test]
    fn each_line_knows_its_version() {
        let conflicts = Conflicts::find(TEXT);
        let spots = |conflicts: &Conflicts, count: usize| -> Vec<Option<Spot>> {
            (0..count).map(|line| Some(conflicts.around(line)?.1)).collect()
        };
        let [upper, lower] = [Version::Upper, Version::Lower];
        let expected = [
            None,
            Some(Spot::Marks(Some(upper))),
            Some(Spot::Line(upper)),
            Some(Spot::Marks(None)),
            Some(Spot::Line(lower)),
            Some(Spot::Line(lower)),
            Some(Spot::Marks(Some(lower))),
            None,
        ];
        assert_eq!(spots(&conflicts, 8), expected);
        let found = spots(&Conflicts::find(OLD), 4);
        assert_eq!(found[1..], [Some(Spot::Marks(None)), Some(Spot::Old), Some(Spot::Marks(None))]);
        assert_eq!((conflicts.next(0), conflicts.next(6), conflicts.next(7)), (0, 0, 1));
        assert_eq!(name_after("<<<<<<< HEAD"), "HEAD");
        assert_eq!(name_after(">>>>>>>"), "");
    }

    #[test]
    fn one_version_or_both_stay_without_the_marks() {
        let [upper, lower] = [Version::Upper, Version::Lower].map(Taken::One);
        assert_eq!(taken(TEXT, upper), "a\nmine\nb\n");
        assert_eq!(taken(TEXT, lower), "a\ntheirs\nand more\nb\n");
        assert_eq!(taken(TEXT, Taken::Both), "a\nmine\ntheirs\nand more\nb\n");
        // The last line has no line break, and the upper version is empty.
        assert_eq!(taken(OLD, upper), "");
        assert_eq!(taken(OLD, lower), "new\n");
        assert_eq!(taken(OLD, Taken::Both), "new\n");
    }

    #[test]
    fn the_conflicts_follow_each_change() {
        let start = format!("{TEXT}{TEXT}");
        let changes = [
            (0..0, "new\n\n"),
            (0..2, ""),
            // Inside a version, over both versions, at the end of the marks and in the marks.
            (17..17, "x\ny"),
            (15..30, ""),
            (14..14, "\n"),
            (2..2, "\n"),
            (4..4, "<"),
            (0..60, "a\nb\nc"),
            (start.len()..start.len(), "<<<<<<< a\n=======\n>>>>>>> b"),
        ];
        for (range, new) in changes {
            let mut conflicts = Conflicts::find(&start);
            let old = Text::from(start.as_str());
            let mut document = Document::new(old.clone());
            let change = Change::new(vec![Edit::new(range.clone(), new), Edit::new(94..94, "\n")]);
            let change =
                change.unwrap_or_else(|_| Change::new(vec![Edit::new(range, new)]).unwrap());
            document.change(&change, None);
            let text = document.text();
            conflicts.follow(&old, text, &change);
            assert_eq!(conflicts, Conflicts::find(&text.to_string()), "{text}");
        }
    }
}
