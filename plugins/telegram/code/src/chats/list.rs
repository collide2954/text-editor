//! The list of chats.

use text_editor_interface::chat::{Entry, list, notice};
use text_editor_interface::{Line, Tone};

use super::label::{label, sender};
use crate::messages::{Chat, ChatId, Content, Message};

pub const fn item(chat: ChatId) -> u64 {
    chat.0.cast_unsigned()
}

pub const fn chat_of(item: u64) -> ChatId {
    ChatId(item.cast_signed())
}

/// Returns the lines for a window with `width` cells. Without chats, they contain the notice.
pub fn lines(chats: &[Chat], text: &str, width: usize) -> Vec<Line> {
    if chats.is_empty() {
        return notice(text, width);
    }
    let entry = |chat: &Chat| {
        let (name_tone, count_tone) =
            if chat.is_muted { (Tone::Quiet, Tone::Quiet) } else { (Tone::Plain, Tone::New) };
        Entry {
            item: item(chat.id),
            count: usize::try_from(chat.unread).unwrap_or(usize::MAX),
            count_tone,
            indent: 0,
            name: chat.name.clone(),
            name_tone,
            when: chat.when.clone(),
            last: chat.last.as_ref().map_or_default(|message| summary(chat, message)),
            last_tone: Tone::Quiet,
        }
    };
    list(&chats.iter().map(entry).collect::<Vec<_>>(), width)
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
