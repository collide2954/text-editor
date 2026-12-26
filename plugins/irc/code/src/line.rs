//! The lines of the IRC protocol, with the message tags of `IRCv3`.

use std::fmt;

use crate::text::without_password;

/// The sender of a line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Source {
    /// The nick of a person, or the name of a server.
    pub name: String,
    pub user: Option<String>,
    pub host: Option<String>,
}

impl Source {
    fn read(text: &str) -> Self {
        let (rest, host) = match text.split_once('@') {
            Some((rest, host)) => (rest, Some(host.to_owned())),
            None => (text, None),
        };
        let (name, user) = match rest.split_once('!') {
            Some((name, user)) => (name, Some(user.to_owned())),
            None => (rest, None),
        };
        Self { name: name.into(), user, host }
    }

    /// Whether this is a server. A nick does not contain a dot.
    pub fn is_server(&self) -> bool {
        self.user.is_none() && self.host.is_none() && self.name.contains('.')
    }
}

/// A line of the protocol.
///
/// No parameter contains a line break, so that a message of the user cannot start another command. Only
/// the last parameter can be empty or contain a space.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Line {
    pub tags: Vec<(String, String)>,
    pub source: Option<Source>,
    pub command: String,
    pub params: Vec<String>,
}

impl Line {
    /// Creates a line for the server.
    pub fn new<'a>(command: &str, params: impl IntoIterator<Item = &'a str>) -> Self {
        let mut params: Vec<String> = params.into_iter().map(clean).collect();
        if let Some((_, middle)) = params.split_last_mut() {
            for param in middle {
                param.retain(|character| character != ' ');
                if param.is_empty() || param.starts_with(':') {
                    param.insert(0, '*');
                }
            }
        }
        Self { command: command.into(), params, ..Self::default() }
    }

    #[must_use]
    pub fn with_tag(mut self, name: &str, value: &str) -> Self {
        self.tags.push((name.into(), value.into()));
        self
    }

    /// Reads a line without its line ending. Returns `None` if it does not have a command.
    pub fn read(text: &str) -> Option<Self> {
        let mut rest = text.trim_start_matches(' ');
        let mut tags = Vec::new();
        if let Some(text) = rest.strip_prefix('@') {
            let (all, after) = text.split_once(' ')?;
            rest = after.trim_start_matches(' ');
            tags = read_tags(all);
        }
        let mut source = None;
        if let Some(text) = rest.strip_prefix(':') {
            let (name, after) = text.split_once(' ')?;
            rest = after.trim_start_matches(' ');
            source = Some(Source::read(name));
        }
        let (command, mut rest) = rest.split_once(' ').unwrap_or((rest, ""));
        if command.is_empty() {
            return None;
        }
        let mut params = Vec::new();
        loop {
            rest = rest.trim_start_matches(' ');
            if let Some(last) = rest.strip_prefix(':') {
                params.push(last.to_owned());
                break;
            }
            if rest.is_empty() {
                break;
            }
            let (param, after) = rest.split_once(' ').unwrap_or((rest, ""));
            params.push(param.to_owned());
            rest = after;
        }
        Some(Self { tags, source, command: command.to_ascii_uppercase(), params })
    }

    /// Returns the value of a tag, unless it is empty.
    pub fn tag(&self, name: &str) -> Option<&str> {
        let tag = self.tags.iter().rev().find(|(tag, _)| tag == name);
        tag.map(|(_, value)| value.as_str()).filter(|value| !value.is_empty())
    }

    /// Returns a parameter, or an empty string without one.
    pub fn param(&self, index: usize) -> &str {
        self.params.get(index).map_or("", String::as_str)
    }

    pub fn last(&self) -> &str {
        self.params.last().map_or("", String::as_str)
    }

    /// Returns the name of the sender, or an empty string without one.
    pub fn sender(&self) -> &str {
        self.source.as_ref().map_or("", |source| &source.name)
    }

    /// Whether the line contains a password.
    fn is_secret(&self) -> bool {
        match self.command.as_str() {
            "PASS" | "AUTHENTICATE" | "OPER" => true,
            // The second parameter is the key of the channel.
            "JOIN" => self.source.is_none() && self.params.len() > 1,
            "PRIVMSG" => without_password(self.param(0), self.param(1)).is_some(),
            _ => false,
        }
    }
}

/// Reads tags, or the attributes of a network of `soju`, which have the same format.
pub fn read_tags(text: &str) -> Vec<(String, String)> {
    let tags = text.split(';').filter(|tag| !tag.is_empty());
    tags.map(|tag| {
        let (name, value) = tag.split_once('=').unwrap_or((tag, ""));
        (name.to_owned(), unescaped(value))
    })
    .collect()
}

/// Replaces the characters that would end the line.
fn clean(param: &str) -> String {
    param.replace(['\r', '\n', '\0'], " ")
}

fn unescaped(value: &str) -> String {
    let mut plain = String::with_capacity(value.len());
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            plain.push(character);
            continue;
        }
        match characters.next() {
            Some(':') => plain.push(';'),
            Some('s') => plain.push(' '),
            Some('r') => plain.push('\r'),
            Some('n') => plain.push('\n'),
            Some(other) => plain.push(other),
            None => {}
        }
    }
    plain
}

fn escaped(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            ';' => text.push_str("\\:"),
            ' ' => text.push_str("\\s"),
            '\\' => text.push_str("\\\\"),
            '\r' => text.push_str("\\r"),
            '\n' => text.push_str("\\n"),
            other => text.push(other),
        }
    }
    text
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, (name, value)) in self.tags.iter().enumerate() {
            f.write_str(if index == 0 { "@" } else { ";" })?;
            f.write_str(name)?;
            if !value.is_empty() {
                write!(f, "={}", escaped(value))?;
            }
        }
        if !self.tags.is_empty() {
            f.write_str(" ")?;
        }
        if let Some(Source { name, user, host }) = &self.source {
            write!(f, ":{name}")?;
            user.as_ref().map_or(Ok(()), |user| write!(f, "!{user}"))?;
            host.as_ref().map_or(Ok(()), |host| write!(f, "@{host}"))?;
            f.write_str(" ")?;
        }
        f.write_str(&self.command)?;
        for (index, param) in self.params.iter().enumerate() {
            let is_last = index + 1 == self.params.len();
            let needs_mark = param.is_empty() || param.starts_with(':') || param.contains(' ');
            f.write_str(if is_last && needs_mark { " :" } else { " " })?;
            f.write_str(param)?;
        }
        Ok(())
    }
}

/// Does not show the parameters of a line with a password.
impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_secret() {
            return write!(f, "{} (hidden)", self.command);
        }
        write!(f, "{:?}", self.to_string())
    }
}

/// Converts the bytes of a line to text. Bytes that are not UTF-8 are read as Latin-1, which some
/// programs still send.
pub fn decoded(bytes: &[u8]) -> String {
    match str::from_utf8(bytes) {
        Ok(text) => text.into(),
        Err(_) => bytes.iter().map(|byte| char::from(*byte)).collect(),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn read(text: &str) -> Line {
        Line::read(text).unwrap()
    }

    #[test]
    fn a_line_has_tags_a_source_a_command_and_parameters() {
        let line = read(
            "@time=2026-12-25T14:02:00.000Z;+a/b;c=x\\sy\\:\\\\\\z :cara!c@host  privmsg   #rust :hi  all ",
        );
        assert_eq!(line.tag("time"), Some("2026-12-25T14:02:00.000Z"));
        assert_eq!(line.tag("+a/b"), None, "an empty value is the same as no value");
        assert_eq!(line.tag("c"), Some("x y;\\z"));
        let source = line.source.as_ref().unwrap();
        assert_eq!((source.name.as_str(), source.user.as_deref()), ("cara", Some("c")));
        assert_eq!(line.command, "PRIVMSG");
        assert_eq!(line.params, ["#rust", "hi  all "]);
    }

    #[test]
    fn odd_lines_are_read_as_the_specifications_say() {
        assert_eq!(read("PING").params, [""; 0]);
        assert_eq!(read("PING :").params, [""]);
        assert_eq!(read("A b  c ").params, ["b", "c"]);
        assert_eq!(read(":irc.example.org 001 ada ::)").params, ["ada", ":)"]);
        assert_eq!(read("@a=1;a=2 PING").tag("a"), Some("2"), "the last one counts");
        assert_eq!(read("@a=b\\ PING").tag("a"), Some("b"));
        assert!(read(":irc.example.org PING").source.unwrap().is_server());
        assert!(!read(":ada@a.example PING").source.unwrap().is_server());
        for text in ["", " ", "@a", ":a", "@a :b", "@a :b "] {
            assert_eq!(Line::read(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_text_of_the_user_cannot_start_a_second_command() {
        let line = Line::new("PRIVMSG", ["#a b", "one\r\nQUIT\0"]);
        assert_eq!(line.to_string(), "PRIVMSG #ab :one  QUIT ");
        assert_eq!(Line::new("KICK", ["", ":x", ""]).to_string(), "KICK * *:x :");
    }

    #[test]
    fn no_debug_output_shows_a_password() {
        for text in [
            "PASS cat",
            "AUTHENTICATE cat",
            "OPER ada cat",
            "JOIN #a cat",
            "PRIVMSG NickServ :identify cat",
        ] {
            assert!(format!("{:?}", read(text)).ends_with(" (hidden)"), "{text}");
        }
        assert_eq!(format!("{:?}", Line::new("NICK", ["ada"])), "\"NICK ada\"");
    }

    #[test]
    fn a_line_in_latin_1_is_readable() {
        assert_eq!(decoded(b"caf\xe9"), "caf\u{e9}");
        assert_eq!(decoded("caf\u{e9}".as_bytes()), "caf\u{e9}");
    }

    proptest! {
        #[test]
        fn no_input_causes_a_panic(text in "\\PC*", bytes: Vec<u8>) {
            let _ = Line::read(&text);
            let _ = Line::read(&decoded(&bytes));
        }

        #[test]
        fn a_line_is_the_same_after_it_was_written(
            tags in proptest::collection::vec(("[a-z+/-]{1,8}", "[^\\x00]{0,12}"), 0..4),
            source in proptest::option::of("[a-z.]{1,9}(![a-z]{1,5})?(@[a-z.:]{1,9})?"),
            command in "[A-Z]{1,8}|[0-9]{3}",
            middle in proptest::collection::vec("[^ :\\r\\n\\x00][^ \\r\\n\\x00]{0,8}", 0..4),
            last in proptest::option::of("[^\\r\\n\\x00]{0,20}"),
        ) {
            let source = source.as_deref().map(Source::read);
            let params = middle.into_iter().chain(last).collect();
            let line = Line { tags, source, command, params };
            let text = line.to_string();
            prop_assert!(!text.contains(['\r', '\n']));
            prop_assert_eq!(Line::read(&text), Some(line));
        }

        #[test]
        fn a_line_for_the_server_is_one_line(params in proptest::collection::vec(".{0,9}", 0..5)) {
            let line = Line::new("A", params.iter().map(String::as_str));
            let text = line.to_string();
            prop_assert!(!text.contains(['\r', '\n', '\0']));
            prop_assert_eq!(Line::read(&text).unwrap().params.len(), params.len());
        }
    }
}
