//! What the buffers of Telegram show: the list of the chats, and a chat with the place at its end
//! where the user writes.

use std::collections::BTreeMap;
use std::ops::Range;

use text_editor_telegram_protocol::{Chat, ChatId, Content, Message, MessageId};
use text_editor_text::Document;
use unicode_width::UnicodeWidthChar;

use crate::colors::Colors;
use crate::differences::Differences;
use crate::listing::{Piece, Tone};
use crate::screen::{Row, View, cut, length};

const GAP: usize = 2;
/// The cells for the number of new messages, and those for a time.
const COUNT: usize = 5;
const TIME: usize = 5;
/// The most cells for a name in the list and in a chat.
const LONGEST_NAME: usize = 24;
const LONGEST_SENDER: usize = 16;
/// What stands before the text that the user writes.
const PROMPT: &str = "> ";

/// A buffer of Telegram.
#[derive(Debug)]
pub enum Talk {
    Chats(ChatList),
    Chat(Room),
}

impl Talk {
    pub fn name(&self) -> &str {
        match self {
            Self::Chats(_) => "*chats*",
            Self::Chat(room) => &room.name,
        }
    }

    /// The cells of the text that the cursor can reach without a scroll to the side.
    pub fn room(&self, width: usize) -> usize {
        let start = match self {
            Self::Chats(list) => list.layout(width).name,
            Self::Chat(_) => PROMPT.len(),
        };
        width.saturating_sub(start)
    }

    /// The cell where the text of a line starts.
    pub fn start(&self, line: usize, width: usize) -> usize {
        match self {
            Self::Chats(list) if list.chats.is_empty() => 0,
            Self::Chats(list) => list.layout(width).name,
            Self::Chat(room) if line < room.lines.len() => 0,
            Self::Chat(_) => PROMPT.len(),
        }
    }

    /// Whether the view goes to the side with the cursor. Only the text of the user does that.
    pub fn moves_sideways(&self, line: usize) -> bool {
        matches!(self, Self::Chat(room) if line >= room.lines.len())
    }

    pub fn rows(
        &self,
        view: &View,
        lines: Range<usize>,
        document: &Document,
        width: usize,
    ) -> Vec<Row> {
        let (colors, differences) = (Colors::default(), Differences::default());
        let still = View { left: 0, cells: width, ..*view };
        let row = |line: usize| {
            let view = if self.moves_sideways(line) { view } else { &still };
            let mut row = view.rows(line..line + 1, document, &colors, &[], &differences).pop()?;
            let start = self.start(line, width);
            row.fringe.is_cut = [false; 2];
            let last = width.saturating_sub(1);
            row.cursors = row.cursors.iter().map(|cell| (cell + start).min(last)).collect();
            let moved = |cells: &Range<usize>| cells.start + start..(cells.end + start).min(width);
            row.selected = row.selected.iter().map(moved).collect();
            if let Some(pieces) = self.pieces(line, width) {
                row.pieces = pieces;
                row.parts.clear();
            } else {
                for part in &mut row.parts {
                    part.cell += start;
                }
            }
            if let Self::Chat(room) = self
                && line == room.lines.len()
            {
                row.pieces.push(Piece { cell: 0, text: PROMPT.into(), tone: Tone::Quiet });
            }
            Some(row)
        };
        let lines = lines.start..lines.end.min(document.text().line_count());
        lines.filter_map(row).collect()
    }

    fn pieces(&self, line: usize, width: usize) -> Option<Vec<Piece>> {
        match self {
            Self::Chats(list) => list.pieces(line, width),
            Self::Chat(room) => room.lines.get(line).map(|line| line.pieces.clone()),
        }
    }
}

/// All chats, with what the user reads when there are none.
#[derive(Debug, Default)]
pub struct ChatList {
    chats: Vec<Chat>,
    notice: String,
}

impl ChatList {
    pub const fn new(chats: Vec<Chat>, notice: String) -> Self {
        Self { chats, notice }
    }

    /// The text has the names, one in each line.
    pub fn text(&self) -> String {
        if self.chats.is_empty() {
            return self.notice.clone();
        }
        self.chats.iter().map(|chat| plain(&chat.name)).collect::<Vec<_>>().join("\n")
    }

    pub fn chat(&self, line: usize) -> Option<ChatId> {
        self.chats.get(line).map(|chat| chat.id)
    }

    pub fn find(&self, chat: ChatId) -> Option<usize> {
        self.chats.iter().position(|other| other.id == chat)
    }

    fn layout(&self, width: usize) -> Layout {
        if self.chats.is_empty() {
            return Layout::default();
        }
        let widest = |part: fn(&Chat) -> &str| {
            self.chats.iter().map(|chat| length(part(chat))).max().unwrap_or_default()
        };
        let name = COUNT + GAP;
        let longest = widest(|chat| &chat.name).clamp(1, LONGEST_NAME);
        let when = name + longest.min(width.saturating_sub(name).max(1)) + GAP;
        Layout { name, when, last: when + widest(|chat| &chat.when) + GAP }
    }

    fn pieces(&self, line: usize, width: usize) -> Option<Vec<Piece>> {
        let chat = self.chats.get(line)?;
        let layout = self.layout(width);
        let tone = if chat.is_muted { Tone::Quiet } else { Tone::Plain };
        let mut pieces = Vec::new();
        let mut put = |cell: usize, end: usize, text: &str, tone| {
            let text = cut(&plain(text), end.min(width).saturating_sub(cell));
            if !text.is_empty() {
                pieces.push(Piece { cell, text, tone });
            }
        };
        if chat.unread > 0 {
            let count = chat.unread.to_string();
            let tone = if chat.is_muted { Tone::Quiet } else { Tone::New };
            put(COUNT.saturating_sub(length(&count)), COUNT, &count, tone);
        }
        put(layout.name, layout.when - GAP, &chat.name, tone);
        put(layout.when, layout.last - GAP, &chat.when, Tone::Quiet);
        if let Some(last) = &chat.last {
            put(layout.last, width, &summary(chat, last), Tone::Quiet);
        }
        Some(pieces)
    }
}

/// The cells where the parts of all lines in the list stand.
#[derive(Clone, Copy, Debug, Default)]
struct Layout {
    name: usize,
    when: usize,
    last: usize,
}

/// A message in one line, with its sender where that is not the name of the chat.
fn summary(chat: &Chat, message: &Message) -> String {
    let words = [label(&message.content).unwrap_or_default(), message.text.clone()];
    let words = words.iter().flat_map(|text| text.split_whitespace()).collect::<Vec<_>>().join(" ");
    let sender = sender(message);
    if message.content == Content::Notice {
        format!("{sender} {words}")
    } else if sender == chat.name {
        words
    } else {
        format!("{sender}: {words}")
    }
}

fn sender(message: &Message) -> &str {
    if message.is_own { "You" } else { &message.sender }
}

/// What stands for all that is not text.
fn label(content: &Content) -> Option<String> {
    match content {
        Content::Text | Content::Notice => None,
        Content::Picture => Some("[Picture]".into()),
        Content::File { name } => Some(format!("[File {name}]")),
        Content::Voice { seconds } => Some(format!("[Voice {}:{:02}]", seconds / 60, seconds % 60)),
        Content::Other(name) => Some(format!("[{name}]")),
    }
}

/// A chat with the messages that Telegram has sent so far.
#[derive(Debug)]
pub struct Room {
    pub id: ChatId,
    name: String,
    messages: BTreeMap<MessageId, Message>,
    /// Telegram has answered, so that the messages have no gap.
    pub is_loaded: bool,
    /// The chat has no message before these.
    pub is_start: bool,
    /// The first message that was new when the chat was opened.
    first_new: Option<MessageId>,
    /// The text that Telegram does not have yet.
    sending: Option<String>,
    /// The lines above the place where the user writes.
    lines: Vec<Line>,
    width: usize,
}

#[derive(Clone, Debug, Default)]
struct Line {
    /// The message whose last line this is.
    ends: Option<MessageId>,
    /// The line stands before the first new message.
    is_border: bool,
    pieces: Vec<Piece>,
}

impl Line {
    fn new(cell: usize, text: impl Into<String>, tone: Tone) -> Self {
        Self { pieces: vec![Piece { cell, text: text.into(), tone }], ..Self::default() }
    }

    fn text(&self) -> String {
        let mut line = String::new();
        for piece in &self.pieces {
            let missing = piece.cell.saturating_sub(length(&line));
            line.extend(std::iter::repeat_n(' ', missing));
            line.push_str(&piece.text);
        }
        line
    }
}

impl Room {
    pub fn new(id: ChatId, name: String, width: usize) -> Self {
        let mut room = Self {
            id,
            name,
            messages: BTreeMap::new(),
            is_loaded: false,
            is_start: false,
            first_new: None,
            sending: None,
            lines: Vec::new(),
            width,
        };
        room.arrange();
        room
    }

    /// Takes the newest messages in place of the old ones.
    pub fn receive(&mut self, messages: Vec<Message>, is_start: bool) {
        // What came during the question can be newer than the answer.
        let last = messages.last().map(|message| message.id);
        self.messages.retain(|id, _| last.is_none_or(|last| *id > last));
        self.is_loaded = true;
        self.receive_earlier(messages, is_start);
    }

    /// Takes the messages before the first one.
    pub fn receive_earlier(&mut self, messages: Vec<Message>, is_start: bool) {
        self.is_start = is_start;
        self.messages.extend(messages.into_iter().map(|message| (message.id, message)));
        self.arrange();
    }

    /// Takes a new message, or the new form of one that is here.
    pub fn hear(&mut self, message: Message) {
        let first = self.first();
        // An old message with a new form has a gap after it.
        if self.is_loaded && !self.is_start && first.is_some_and(|first| message.id < first) {
            return;
        }
        self.messages.insert(message.id, message);
        self.arrange();
    }

    pub fn delete(&mut self, messages: &[MessageId]) {
        for id in messages {
            self.messages.remove(id);
        }
        self.arrange();
    }

    pub const fn width(&self) -> usize {
        self.width
    }

    pub fn set_width(&mut self, width: usize) {
        self.width = width;
        self.arrange();
    }

    pub fn send(&mut self, text: Option<String>) {
        self.sending = text;
        self.arrange();
    }

    pub const fn is_sending(&self) -> bool {
        self.sending.is_some()
    }

    pub fn first(&self) -> Option<MessageId> {
        self.messages.keys().next().copied()
    }

    /// The number of messages that other people wrote.
    pub fn received(&self) -> usize {
        self.messages.values().filter(|message| !message.is_own).count()
    }

    /// Marks the place before the last messages of other people, which are new.
    pub fn mark_new(&mut self, count: usize) {
        let others = self.messages.values().rev().filter(|message| !message.is_own);
        self.first_new = others.take(count).last().map(|message| message.id);
        self.arrange();
    }

    /// The line before the first new message.
    pub fn border(&self) -> Option<usize> {
        self.lines.iter().position(|line| line.is_border)
    }

    /// The number of lines above the place where the user writes.
    pub fn height(&self) -> usize {
        self.lines.len()
    }

    /// The last message that ends above a line. The window shows it in full, or its end.
    pub fn last_above(&self, line: usize) -> Option<MessageId> {
        self.lines[..line.min(self.lines.len())].iter().rev().find_map(|line| line.ends)
    }

    /// The first message that ends in a line or after it.
    pub fn message_from(&self, line: usize) -> Option<MessageId> {
        self.lines.get(line..)?.iter().find_map(|line| line.ends)
    }

    /// The line in which a message ends. The next message stands in for one that is gone.
    pub fn end_of(&self, message: MessageId) -> Option<usize> {
        self.lines.iter().position(|line| line.ends.is_some_and(|other| other >= message))
    }

    /// The text above the place where the user writes, with the end of its last line.
    pub fn text(&self) -> String {
        let mut text = String::new();
        for line in &self.lines {
            text.push_str(&line.text());
            text.push('\n');
        }
        text
    }

    /// Breaks all messages into lines.
    fn arrange(&mut self) {
        let senders = self.messages.values().map(|message| length(&plain(sender(message))));
        let own = self.sending.as_ref().map(|_| 3);
        let names = senders.chain(own).max().unwrap_or_default().min(LONGEST_SENDER);
        let start = TIME + GAP + names + GAP;
        let cells = self.width.saturating_sub(start).max(8);
        let mut lines = Vec::new();
        let mut day = "";
        let mut last = None;
        for message in self.messages.values() {
            if message.time.day != day {
                if !day.is_empty() {
                    lines.push(Line::default());
                }
                day = &message.time.day;
                lines.push(Line::new(0, day, Tone::Quiet));
                last = None;
            }
            if self.first_new == Some(message.id) {
                let border = Line::new(0, "New messages", Tone::New);
                lines.push(Line { is_border: true, ..border });
                last = None;
            }
            let sender = sender(message);
            let from = (last != Some(sender)).then_some(sender);
            last = Some(sender);
            let label = label(&message.content).map(|label| (label, Tone::Quiet));
            let mut words = Vec::from_iter(label);
            if message.content == Content::Notice {
                words.push((format!("{sender} {}", message.text), Tone::Quiet));
            } else if !message.text.is_empty() {
                words.push((message.text.clone(), Tone::Plain));
            }
            let from = from.filter(|_| message.content != Content::Notice);
            let head = [(0, message.time.clock.as_str()), (TIME + GAP, from.unwrap_or_default())];
            add(&mut lines, head, start, cells, &words);
            if message.content == Content::Notice {
                last = None;
            }
            if let Some(line) = lines.last_mut() {
                line.ends = Some(message.id);
            }
        }
        if let Some(text) = &self.sending {
            let from = if last == Some("You") { "" } else { "You" };
            let words = [(text.clone(), Tone::Quiet)];
            add(&mut lines, [(0, "..."), (TIME + GAP, from)], start, cells, &words);
        }
        if lines.is_empty() {
            let text = if self.is_loaded { "No messages yet" } else { "Reading the messages" };
            lines.push(Line::new(0, text, Tone::Quiet));
        }
        self.lines = lines;
    }
}

/// Adds the lines of a message. Its time and its sender stand beside the first one.
fn add(
    lines: &mut Vec<Line>,
    head: [(usize, &str); 2],
    start: usize,
    cells: usize,
    words: &[(String, Tone)],
) {
    let mut head = Some(head);
    let wrapped = words.iter().flat_map(|(text, tone)| {
        wrap(&plain(text), cells).into_iter().map(move |line| (line, *tone))
    });
    for (text, tone) in wrapped {
        let mut line = Line::default();
        for (cell, text) in head.take().into_iter().flatten().filter(|(_, text)| !text.is_empty()) {
            let text = cut(&plain(text), start - GAP - cell);
            line.pieces.push(Piece { cell, text, tone: Tone::Quiet });
        }
        line.pieces.push(Piece { cell: start, text, tone });
        lines.push(line);
    }
}

/// A text without characters that move the cursor of a terminal or the text beside them.
fn plain(text: &str) -> String {
    let shown = text
        .chars()
        .filter(|c| !matches!(c, '\r' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
    shown
        .map(|c| {
            if c == '\t' {
                ' '
            } else if c.is_control() && c != '\n' {
                '\u{fffd}'
            } else {
                c
            }
        })
        .collect()
}

/// Breaks a text into lines with at most so many cells, at a space where there is one.
fn wrap(text: &str, cells: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let mut rest = line.trim_end();
        loop {
            let (end, next) = first_line(rest, cells);
            lines.push(rest[..end].to_owned());
            if next >= rest.len() {
                break;
            }
            rest = &rest[next..];
        }
    }
    lines
}

/// Where the first line of a text ends, and where the next one starts.
fn first_line(text: &str, cells: usize) -> (usize, usize) {
    let mut used = 0;
    let mut space = None;
    for (at, character) in text.char_indices() {
        used += character.width().unwrap_or(1);
        if used > cells && at > 0 {
            return match space {
                _ if character == ' ' => (at, at + 1),
                Some(space) => (space, space + 1),
                None => (at, at),
            };
        }
        if character == ' ' && !text[..at].trim_start().is_empty() {
            space = Some(at);
        }
    }
    (text.len(), text.len())
}

#[cfg(test)]
mod tests {
    use text_editor_telegram_protocol::Time;

    use super::*;

    #[test]
    fn a_text_breaks_at_a_space_where_there_is_one() {
        let cases = [
            ("one two three", 7, &["one two", "three"][..]),
            ("one two three", 8, &["one two", "three"]),
            ("abcdefgh ij", 4, &["abcd", "efgh", "ij"]),
            ("one\n\ntwo", 9, &["one", "", "two"]),
            ("  indented text", 8, &["  indent", "ed text"]),
            ("\u{6f22}\u{5b57}\u{6f22}", 4, &["\u{6f22}\u{5b57}", "\u{6f22}"]),
            ("", 4, &[""]),
        ];
        for (text, cells, lines) in cases {
            assert_eq!(wrap(text, cells), lines, "{text:?}");
        }
    }

    fn message(id: i32, sender: &str, text: &str) -> Message {
        let time = Time { day: "Friday, 25 December 2026".into(), clock: "18:02".into() };
        let (is_own, content) = (sender.is_empty(), Content::Text);
        Message {
            id: MessageId(id),
            sender: sender.into(),
            is_own,
            time,
            content,
            text: text.into(),
        }
    }

    fn room(messages: Vec<Message>) -> Room {
        let mut room = Room::new(ChatId(1), "Anna".into(), 30);
        room.receive(messages, true);
        room
    }

    #[test]
    fn a_chat_shows_each_sender_once_in_a_row() {
        let mut room = room(vec![
            message(1, "Anna", "Are you coming tonight?"),
            message(2, "Anna", "Bring a salad"),
            message(3, "", "Yes"),
        ]);
        let text = "\
Friday, 25 December 2026
18:02  Anna  Are you coming
             tonight?
18:02        Bring a salad
18:02  You   Yes
";
        assert_eq!(room.text(), text);
        room.mark_new(1);
        assert_eq!(room.border(), Some(3));
        assert_eq!(room.last_above(3), Some(MessageId(1)));
        assert_eq!(room.last_above(2), None, "its end is not on the screen");
    }

    #[test]
    fn what_is_no_text_has_a_label() {
        let content = [
            Content::Picture,
            Content::Voice { seconds: 67 },
            Content::Notice,
            Content::File { name: "plan.pdf".into() },
        ];
        let messages = (1..).zip(content).map(|(id, content)| {
            let text = if content == Content::Notice { "joined the group" } else { "" };
            Message { content, ..message(id, "Ben", text) }
        });
        let text = room(messages.collect()).text();
        let lines: Vec<_> = text.lines().skip(1).collect();
        let wanted = [
            "18:02  Ben  [Picture]",
            "18:02       [Voice 1:07]",
            "18:02       Ben joined the",
            "            group",
            "18:02  Ben  [File plan.pdf]",
        ];
        assert_eq!(lines, wanted);
    }

    #[test]
    fn an_old_message_with_a_new_form_leaves_no_gap() {
        let mut room = Room::new(ChatId(1), "Anna".into(), 60);
        room.hear(message(7, "Anna", "seven"));
        room.hear(message(2, "Anna", "two"));
        room.receive(vec![message(5, "Anna", "five"), message(6, "Anna", "six")], false);
        room.hear(message(3, "Anna", "three"));
        room.hear(message(6, "Anna", "six again"));
        let words = room.text();
        let words: Vec<_> = words.lines().skip(1).map(|line| &line[13..]).collect();
        assert_eq!(words, ["five", "six again", "seven"]);
    }

    #[test]
    fn no_character_of_a_message_moves_the_rest() {
        assert_eq!(plain("a\u{1b}[2J\tb\u{202e}c\r\nd"), "a\u{fffd}[2J bc\nd");
    }
}
