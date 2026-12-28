//! The common look of the plugins for chats, with a list of the chats and the messages of a chat.

use crate::text::{cut, length, plain, plain_name, wrap};
use crate::{Line, Piece, Tone, skeleton};

/// The number of cells between two columns.
const GAP: usize = 2;
/// The width of the number of new messages.
const COUNT: usize = 5;
/// The cell where the names start in the list.
pub const NAME: usize = COUNT + GAP;
/// The maximum width of a name in the list.
const LONGEST_NAME: usize = 24;
/// The width of a time.
const TIME: usize = 5;
/// The maximum width of the name of a sender.
const LONGEST_SENDER: usize = 16;
/// The smallest width for the text of a message. In a smaller window, the end is not visible.
const SMALLEST_TEXT: usize = 8;
/// The usual widths of a name in the list, of a sender and of a text, for chats that are not loaded.
const USUAL_NAME: usize = 16;
const USUAL_SENDER: usize = 8;
const USUAL_TEXT: usize = 56;
/// The number of lines of a chat that is not loaded. They fill the window, so that the input is
/// already at its end.
const UNLOADED: usize = 80;

/// Returns a line with one text, which starts at the cell `start`.
pub fn line(start: usize, text: impl Into<String>, tone: Tone) -> Line {
    let pieces = vec![Piece::new(start, text, tone)];
    Line { pieces, ..Line::default() }
}

/// Returns the lines of a notice that a view shows instead of its content.
pub fn notice(text: &str, width: usize) -> Vec<Line> {
    let lines = wrap(&plain(text), width.max(SMALLEST_TEXT)).into_iter();
    lines.map(|text| line(0, text, Tone::Plain)).collect()
}

/// A line in a list of chats.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub item: u64,
    /// The number of new messages.
    pub count: usize,
    pub count_tone: Tone,
    /// The number of cells before the name.
    pub indent: usize,
    pub name: String,
    pub name_tone: Tone,
    /// The time of the last message.
    pub when: String,
    /// The last message.
    pub last: String,
    pub last_tone: Tone,
}

/// Returns the lines of a list of chats for a window with `width` cells.
pub fn list(entries: &[Entry], width: usize) -> Vec<Line> {
    let widest = |cells: fn(&Entry) -> usize| entries.iter().map(cells).max().unwrap_or_default();
    let longest = widest(|entry| entry.indent + length(&plain(&entry.name))).clamp(1, LONGEST_NAME);
    let when = NAME + longest.min(width.saturating_sub(NAME).max(1)) + GAP;
    let last = when + widest(|entry| length(&entry.when)) + GAP;
    let line = |entry: &Entry| {
        let mut pieces = Vec::new();
        let mut put = |start: usize, end: usize, text: &str, tone| {
            let text = cut(&plain(text), end.min(width).saturating_sub(start));
            if !text.is_empty() {
                pieces.push(Piece::new(start, text, tone));
            }
        };
        if entry.count > 0 {
            let text = entry.count.to_string();
            put(COUNT.saturating_sub(length(&text)), COUNT, &text, entry.count_tone);
        }
        put(NAME + entry.indent, when - GAP, &entry.name, entry.name_tone);
        put(when, last - GAP, &entry.when, Tone::Quiet);
        put(last, width, &entry.last, entry.last_tone);
        Line { pieces, item: Some(entry.item), strip: None }
    };
    entries.iter().map(line).collect()
}

/// Returns the bars in place of a list of chats that is still loading.
pub fn list_skeleton(width: usize) -> Vec<Line> {
    let when = NAME + USUAL_NAME + GAP;
    let last = when + TIME + GAP;
    let columns = [(NAME, USUAL_NAME), (when, TIME), (last, USUAL_TEXT)];
    skeleton::lines(
        &columns.map(|(start, own)| (start, fitting(start, own, width))),
        skeleton::ROWS,
    )
}

/// Returns the bars in place of the messages of a chat that is still loading. Every third line
/// continues a message.
pub fn talk_skeleton(width: usize) -> Vec<Line> {
    let start = TIME + GAP + USUAL_SENDER + GAP;
    let columns = [(0, TIME), (TIME + GAP, USUAL_SENDER), (start, USUAL_TEXT)];
    let columns = columns.map(|(start, own)| (start, fitting(start, own, width)));
    let mut lines = skeleton::lines(&columns, UNLOADED);
    for line in lines.iter_mut().skip(1).step_by(3) {
        line.pieces.retain(|piece| usize::from(piece.cell) >= start);
    }
    lines
}

/// Returns the part of a width that fits into the window.
fn fitting(start: usize, own: usize, width: usize) -> usize {
    own.min(width.saturating_sub(start))
}

/// The reactions to a message with the same emoji.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reaction {
    pub emoji: String,
    pub count: usize,
    /// Whether one of them is from the user.
    pub is_own: bool,
}

/// The lines of a chat. They show the time, the sender and the text of each message in columns, and
/// the sender only once for several messages in a row.
#[derive(Debug)]
pub struct Talk {
    lines: Vec<Line>,
    /// The cell where the texts start.
    start: usize,
    width: usize,
    day: String,
    last: Option<String>,
}

impl Talk {
    /// Creates the lines for a window with `width` cells. `senders` are the senders of all messages.
    pub fn new<'a>(senders: impl IntoIterator<Item = &'a str>, width: usize) -> Self {
        let names = senders.into_iter().map(|sender| length(&plain(sender))).max();
        let names = names.unwrap_or_default().min(LONGEST_SENDER);
        let start = TIME + GAP + names + GAP;
        Self { lines: Vec::new(), start, width, day: String::new(), last: None }
    }

    /// Returns the cell where the texts start.
    pub const fn start(&self) -> usize {
        self.start
    }

    /// Returns the number of cells for the text of a message.
    pub fn cells(&self) -> usize {
        self.width.saturating_sub(self.start).max(SMALLEST_TEXT)
    }

    /// Returns the lines for the text of a message, which [`Talk::add`] needs.
    pub fn text(&self, text: &str, tone: Tone) -> Vec<Line> {
        let lines = wrap(&plain(text), self.cells()).into_iter();
        lines.map(|text| line(self.start, text, tone)).collect()
    }

    /// Returns the line above a reply that quotes the start of the original message, or a bar while the
    /// original is loading.
    pub fn quote(&self, text: Option<&str>) -> Line {
        let Some(text) = text else {
            let bar = skeleton::piece(self.start, self.cells().min(USUAL_TEXT / 2));
            return Line { pieces: vec![bar], ..Line::default() };
        };
        let words = plain(text).split_whitespace().collect::<Vec<_>>().join(" ");
        line(self.start, cut(&format!("> {words}"), self.cells()), Tone::Quiet)
    }

    /// Returns the lines with the reactions below a message. Only the ones that include the user are
    /// not dimmed.
    pub fn reactions(&self, reactions: &[Reaction]) -> Vec<Line> {
        let mut lines: Vec<Line> = Vec::new();
        let mut end = 0;
        for Reaction { emoji, count, is_own } in reactions {
            let text = cut(&format!("{} {count}", plain_name(emoji)), self.cells());
            if lines.is_empty() || end + length(&text) > self.cells() {
                lines.push(Line::default());
                end = 0;
            }
            let start = self.start + end;
            end += length(&text) + GAP;
            let tone = if *is_own { Tone::Plain } else { Tone::Quiet };
            if let Some(line) = lines.last_mut() {
                line.pieces.push(Piece::new(start, text, tone));
            }
        }
        lines
    }

    /// Adds a short note such as `(edited)` after the last line of a message, or below it if there is
    /// not enough space.
    pub fn note(&self, lines: &mut Vec<Line>, note: &str) {
        let end = |line: &Line| {
            line.pieces.last().map(|piece| usize::from(piece.cell) + length(&piece.text) + 1)
        };
        let last = lines.last_mut().filter(|line| line.strip.is_none());
        let place = last.and_then(|line| end(line).map(|end| (line, end)));
        match place.filter(|(_, end)| end + length(note) <= self.start + self.cells()) {
            Some((line, end)) => {
                line.pieces.push(Piece::new(end, note, Tone::Quiet));
            }
            None => lines.push(line(self.start, cut(note, self.cells()), Tone::Quiet)),
        }
    }

    /// Writes the date before the first message of a day.
    pub fn day(&mut self, day: &str) {
        if self.day == day {
            return;
        }
        if !self.day.is_empty() {
            self.lines.push(Line::default());
        }
        self.lines.push(line(0, day, Tone::Quiet));
        day.clone_into(&mut self.day);
        self.last = None;
    }

    /// Marks the start of the new messages. Returns the number of the line.
    pub fn mark_new(&mut self) -> usize {
        self.lines.push(line(0, "New messages", Tone::New));
        self.last = None;
        self.lines.len() - 1
    }

    /// Adds a message with the lines of its content. A line with another item keeps it. A message
    /// without a sender describes an event.
    pub fn add(
        &mut self,
        item: u64,
        clock: &str,
        sender: Option<(&str, Tone)>,
        mut content: Vec<Line>,
    ) {
        for line in &mut content {
            line.item.get_or_insert(item);
        }
        let from = sender.filter(|(name, _)| self.last.as_deref() != Some(name));
        self.last = sender.map(|(name, _)| name.to_owned());
        if let Some(line) = content.first_mut() {
            let head =
                [Some((0, clock, Tone::Quiet)), from.map(|(name, tone)| (TIME + GAP, name, tone))];
            for (place, (first, text, tone)) in head.into_iter().flatten().enumerate() {
                let text = cut(&plain(text), self.start - GAP - first);
                line.pieces.insert(place, Piece::new(first, text, tone));
            }
        }
        self.lines.append(&mut content);
    }

    pub fn into_lines(self) -> Vec<Line> {
        self.lines
    }
}

/// Returns the items whose last line is before the line `end`. The last one is first.
pub fn items_before(lines: &[Line], end: usize) -> impl Iterator<Item = u64> {
    let item = |line: usize| lines.get(line).and_then(|line| line.item);
    (0..end.min(lines.len()))
        .rev()
        .filter_map(move |line| item(line).filter(|own| item(line + 1) != Some(*own)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> Vec<String> {
        let text = |line: &Line| {
            line.pieces.iter().fold(String::new(), |text, piece| {
                format!("{text:width$}{}", piece.text, width = usize::from(piece.cell))
            })
        };
        lines.iter().map(text).collect()
    }

    #[test]
    fn a_list_has_columns() {
        let entry = |count, indent, name: &str, last: &str| Entry {
            count,
            indent,
            name: name.into(),
            when: if count > 0 { "18:02".into() } else { String::new() },
            last: last.into(),
            ..Entry::default()
        };
        let entries =
            [entry(0, 0, "Libera", "brett"), entry(12, 2, "#rust", "anna: a\u{202e} long text")];
        let lines = list(&entries, 34);
        assert_eq!(
            text(&lines),
            ["       Libera          brett", "   12    #rust  18:02  anna: a lo\u{2026}"]
        );
        for width in 0..12 {
            list(&entries, width);
        }
        assert_eq!(text(&notice("One two\nthree", 4)), ["One two", "three"]);
    }

    #[test]
    fn a_reply_has_a_quote_and_reactions() {
        let mut talk = Talk::new(["Ben"], 26);
        let quote = Line { item: Some(7), ..talk.quote(Some("Anna: Are you\n coming tonight?")) };
        let mut content = vec![quote];
        content.extend(talk.text("Yes", Tone::Plain));
        talk.note(&mut content, "(edited)");
        let reaction = |emoji: &str, count, is_own| Reaction { emoji: emoji.into(), count, is_own };
        let all = [reaction("a", 1, false), reaction("b", 12, true), reaction("c", 100, false)];
        content.extend(talk.reactions(&all));
        talk.add(1, "18:02", Some(("Ben", Tone::Quiet)), content);
        let lines = talk.into_lines();
        let wanted = [
            "18:02  Ben  > Anna: Are y\u{2026}",
            "            Yes (edited)",
            "            a 1  b 12",
            "            c 100",
        ];
        assert_eq!(text(&lines), wanted);
        assert_eq!(lines.iter().map(|line| line.item).collect::<Vec<_>>(), [7, 1, 1, 1].map(Some));
        assert_eq!(items_before(&lines, 4).collect::<Vec<_>>(), [1, 7]);
        let tones = lines[2].pieces.iter().map(|piece| piece.tone).collect::<Vec<_>>();
        assert_eq!(tones, [Tone::Quiet, Tone::Plain]);
    }

    #[test]
    fn the_bars_are_in_the_columns_of_the_messages() {
        let mut talk = Talk::new(["Benjamin"], 60);
        talk.add(1, "18:02", Some(("Benjamin", Tone::Quiet)), talk.text("Yes", Tone::Plain));
        let cells = |line: &Line| line.pieces.iter().map(|piece| piece.cell).collect::<Vec<_>>();
        let bars = talk_skeleton(60);
        assert_eq!(cells(&bars[0]), cells(&talk.into_lines()[0]));
        assert_eq!(cells(&bars[1]).len(), 1);
        let entry = Entry {
            name: "a name with 16 c".into(),
            when: "18:02".into(),
            last: "Yes".into(),
            ..Entry::default()
        };
        assert_eq!(cells(&list_skeleton(60)[0]), cells(&list(&[entry], 60)[0]));
        for lines in [bars, list_skeleton(60)] {
            let ends = lines.iter().flat_map(|line| &line.pieces);
            assert!(ends.into_iter().all(|own| usize::from(own.cell) + own.text.len() <= 60));
        }
    }

    #[test]
    fn a_note_does_not_leave_the_window() {
        let talk = Talk::new(["Ben"], 26);
        let mut lines = talk.text("a line of 14 c", Tone::Plain);
        talk.note(&mut lines, "(edited)");
        assert_eq!(text(&lines), ["            a line of 14 c", "            (edited)"]);
        let mut empty = Vec::new();
        talk.note(&mut empty, "(edited)");
        assert_eq!(empty.len(), 1);
        for width in 0..20 {
            let talk = Talk::new(["Ben"], width);
            talk.quote(Some("a long text"));
            talk.quote(None);
            talk_skeleton(width);
            list_skeleton(width);
            talk.reactions(&[Reaction { emoji: "a long name".into(), count: 1, is_own: true }]);
            talk.note(&mut Vec::new(), "(edited)");
        }
    }

    #[test]
    fn a_sender_is_shown_once_in_a_row() {
        let mut talk = Talk::new(["Anna", "Ben"], 26);
        talk.day("Friday");
        let anna = Some(("Anna", Tone::Quiet));
        talk.add(1, "18:02", anna, talk.text("one two three four", Tone::Plain));
        talk.add(2, "18:03", anna, talk.text("five", Tone::Plain));
        talk.day("Friday");
        assert_eq!(talk.mark_new(), 4);
        talk.add(3, "18:04", anna, talk.text("six", Tone::Plain));
        talk.add(4, "18:05", None, talk.text("Ben left", Tone::Quiet));
        talk.day("Saturday");
        talk.add(5, "00:01", anna, talk.text("seven", Tone::Plain));
        let lines = talk.into_lines();
        let wanted = [
            "Friday",
            "18:02  Anna  one two three",
            "             four",
            "18:03        five",
            "New messages",
            "18:04  Anna  six",
            "18:05        Ben left",
            "",
            "Saturday",
            "00:01  Anna  seven",
        ];
        assert_eq!(text(&lines), wanted);
        let before = |end| items_before(&lines, end).next();
        assert_eq!([0, 2, 3, 5, 99].map(before), [None, None, Some(1), Some(2), Some(5)]);
    }
}
