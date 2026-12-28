//! The list of chats.

use text_editor_interface::chat::{Entry, list, list_skeleton, notice};
use text_editor_interface::{Line, Tone};

use super::label::{sender, summary, words};
use crate::messages::{Chat, ChatId, Content, Message};

pub const fn item(chat: ChatId) -> u64 {
    chat.0.cast_unsigned()
}

pub const fn chat_of(item: u64) -> ChatId {
    ChatId(item.cast_signed())
}

/// Returns the lines for a window with `width` cells. Without chats, they contain the notice, or bars
/// if there is none because the list is still loading.
pub fn lines(chats: &[Chat], text: Option<&str>, width: usize) -> Vec<Line> {
    if chats.is_empty() {
        return text.map_or_else(|| list_skeleton(width), |text| notice(text, width));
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
            last: chat.last.as_ref().map_or_default(|message| last(chat, message)),
            last_tone: Tone::Quiet,
        }
    };
    list(&chats.iter().map(entry).collect::<Vec<_>>(), width)
}

/// Returns a message in one line. It starts with the sender if that is not the name of the chat.
fn last(chat: &Chat, message: &Message) -> String {
    if message.content != Content::Notice && sender(message) == chat.name {
        words(message)
    } else {
        summary(message)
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
        let lines = lines(&[], Some("There is no connection.\n\nthe cable is out"), 16);
        let texts: Vec<_> = lines.iter().map(|line| line.pieces[0].text.as_str()).collect();
        assert_eq!(texts, ["There is no", "connection.", "", "the cable is out"]);
    }
}
