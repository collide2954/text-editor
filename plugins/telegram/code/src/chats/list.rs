//! The list of chats.

use text_editor_interface::text::{cut, length, plain, wrap};
use text_editor_interface::{Line, Piece, Tone};

use super::label::{label, sender};
use super::{GAP, cell};
use crate::messages::{Chat, ChatId, Content, Message};

/// The width of the number of unread messages.
const COUNT: usize = 5;
/// The cell where the names start.
pub const NAME: usize = COUNT + GAP;
/// The maximum width of a name.
const LONGEST_NAME: usize = 24;

pub const fn item(chat: ChatId) -> u64 {
    chat.0.cast_unsigned()
}

pub const fn chat_of(item: u64) -> ChatId {
    ChatId(item.cast_signed())
}

/// Returns the lines for a window with `width` cells. Without chats, they contain the notice.
pub fn lines(chats: &[Chat], notice: &str, width: usize) -> Vec<Line> {
    if chats.is_empty() {
        let line = |text| Line {
            pieces: vec![Piece { cell: 0, text, tone: Tone::Plain }],
            ..Line::default()
        };
        return wrap(&plain(notice), width.max(8)).into_iter().map(line).collect();
    }
    let widest = |part: fn(&Chat) -> &str| {
        chats.iter().map(|chat| length(part(chat))).max().unwrap_or_default()
    };
    let longest = widest(|chat| &chat.name).clamp(1, LONGEST_NAME);
    let when = NAME + longest.min(width.saturating_sub(NAME).max(1)) + GAP;
    let last = when + widest(|chat| &chat.when) + GAP;
    let line = |chat: &Chat| {
        let mut pieces = Vec::new();
        let mut put = |start: usize, end: usize, text: &str, tone| {
            let text = cut(&plain(text), end.min(width).saturating_sub(start));
            if !text.is_empty() {
                pieces.push(Piece { cell: cell(start), text, tone });
            }
        };
        let (name, count) =
            if chat.is_muted { (Tone::Quiet, Tone::Quiet) } else { (Tone::Plain, Tone::New) };
        if chat.unread > 0 {
            let text = chat.unread.to_string();
            put(COUNT.saturating_sub(length(&text)), COUNT, &text, count);
        }
        put(NAME, when - GAP, &chat.name, name);
        put(when, last - GAP, &chat.when, Tone::Quiet);
        if let Some(message) = &chat.last {
            put(last, width, &summary(chat, message), Tone::Quiet);
        }
        Line { pieces, item: Some(item(chat.id)), strip: None }
    };
    chats.iter().map(line).collect()
}

/// Returns a message in one line. It starts with the sender if that is not the name of the chat.
fn summary(chat: &Chat, message: &Message) -> String {
    let words = [label(&message.content, None).unwrap_or_default(), message.text.clone()];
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_has_a_negative_number_and_an_item() {
        for chat in [ChatId(1), ChatId(-2), ChatId(i64::MIN)] {
            assert_eq!(chat_of(item(chat)), chat);
        }
    }

    #[test]
    fn a_long_notice_is_wrapped() {
        let lines = lines(&[], "There is no connection.\n\nthe cable is out", 16);
        let texts: Vec<_> = lines.iter().map(|line| line.pieces[0].text.as_str()).collect();
        assert_eq!(texts, ["There is no", "connection.", "", "the cable is out"]);
    }
}
