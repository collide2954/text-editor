//! The labels for what is not text in a message.

use text_editor_interface::text::{plain_name, short};

use crate::messages::{Content, FileKind, Message};

pub fn sender(message: &Message) -> &str {
    if message.is_own { "You" } else { &message.sender }
}

/// The state of a file that is being saved, or of a voice message that is playing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    /// The ID of the request.
    pub id: u64,
    /// The part that is done, and the whole if the content does not have it.
    pub progress: Option<(String, Option<String>)>,
}

/// Returns the label for content that is not text.
pub fn label(content: &Content, transfer: Option<&Transfer>) -> Option<String> {
    let progress = transfer.and_then(|transfer| transfer.progress.as_ref());
    match content {
        Content::Text | Content::Notice => None,
        Content::Picture { .. } => Some(match progress {
            Some((done, Some(total))) => format!("[Picture, {done} of {total}]"),
            _ => "[Picture]".into(),
        }),
        Content::File { kind, name, size } => {
            let kind = match kind {
                FileKind::Plain => "File",
                FileKind::Sound => "Sound",
                FileKind::Video => "Video",
                FileKind::VideoMessage => "Video message",
                FileKind::Animation => "Animation",
            };
            Some(file_label(kind, name, *size, progress.map(|(done, _)| done.as_str())))
        }
        Content::Voice { seconds } => {
            let length = duration(*seconds);
            Some(match progress {
                Some((done, _)) => format!("[Voice {done} of {length}]"),
                None => format!("[Voice {length}]"),
            })
        }
        Content::Other(name) => Some(format!("[{name}]")),
    }
}

/// Returns the label and the text of a message in one line, after the name of its sender.
pub fn summary(message: &Message) -> String {
    let gap = if message.content == Content::Notice { " " } else { ": " };
    format!("{}{gap}{}", sender(message), words(message))
}

/// Returns the label and the text of a message in one line.
pub fn words(message: &Message) -> String {
    let words = [label(&message.content, None).unwrap_or_default(), message.text.clone()];
    words.iter().flat_map(|text| text.split_whitespace()).collect::<Vec<_>>().join(" ")
}

/// Returns the label for a file. `done` is the size of the part that is already transferred.
pub fn file_label(kind: &str, name: &str, size: u64, done: Option<&str>) -> String {
    let gap = if name.is_empty() { "" } else { " " };
    let done = done.map_or_default(|done| format!("{done} of "));
    format!("[{kind}{gap}{name}, {done}{}]", short(size))
}

/// Formats a number of seconds, such as `1:07`.
pub fn duration(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Returns a message whose names have one line each.
pub fn with_plain_names(mut message: Message) -> Message {
    message.sender = plain_name(&message.sender);
    if let Content::File { name, .. } = &mut message.content {
        *name = plain_name(name);
    }
    message
}
