//! The properties that a server announces with `RPL_ISUPPORT`.

/// The upper and lower case of names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaseMapping {
    Ascii,
    /// Also `[]\~` are the upper case of `{}|^`.
    #[default]
    Rfc1459,
    /// The same without `~` and `^`.
    Strict,
    Unicode,
}

impl CaseMapping {
    /// Returns a name in lower case.
    pub fn fold(self, name: &str) -> String {
        let fold = |character: char| match character {
            '[' if self.is_rfc() => '{',
            ']' if self.is_rfc() => '}',
            '\\' if self.is_rfc() => '|',
            '~' if self == Self::Rfc1459 => '^',
            other => other.to_ascii_lowercase(),
        };
        if self == Self::Unicode { name.to_lowercase() } else { name.chars().map(fold).collect() }
    }

    fn is_rfc(self) -> bool {
        matches!(self, Self::Rfc1459 | Self::Strict)
    }

    pub fn is_same(self, one: &str, other: &str) -> bool {
        self.fold(one) == self.fold(other)
    }
}

/// Whether a mode of a channel has a parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parameter {
    /// Also if the mode is removed.
    Always,
    /// Only if the mode is set.
    WhenSet,
    Never,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub case: CaseMapping,
    /// The name of the network.
    pub network: Option<String>,
    channel_types: String,
    /// The modes of members and their signs, such as `o` and `@`, with the highest first.
    members: Vec<(char, char)>,
    /// The signs that can precede a channel, for a message to only a part of its members.
    status_targets: String,
    /// The other modes of a channel, in the four groups of the standard.
    modes: [String; 4],
    pub nick_length: Option<usize>,
    /// The length of a line in bytes, with the line ending but without tags.
    pub line_length: usize,
    /// The number of messages in one request for old ones, if the server limits it.
    pub history: Option<usize>,
    /// The network of `soju` that this connection belongs to.
    pub bouncer_network: Option<String>,
    /// Whether the server limits the rate itself, so that the client can send at any rate.
    pub has_safe_rate: bool,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            case: CaseMapping::default(),
            network: None,
            channel_types: "#&".into(),
            members: vec![('o', '@'), ('v', '+')],
            status_targets: String::new(),
            modes: ["beI", "k", "l", "imnpst"].map(String::from),
            nick_length: None,
            line_length: 512,
            history: None,
            bouncer_network: None,
            has_safe_rate: false,
        }
    }
}

impl Server {
    /// Reads one item of the list. Returns whether the case of names has changed.
    pub fn read(&mut self, item: &str) -> bool {
        let (name, value) = item.split_once('=').unwrap_or((item, ""));
        let value = unescaped(value);
        let old = self.case;
        match name {
            "CASEMAPPING" => {
                self.case = match value.as_str() {
                    "ascii" => CaseMapping::Ascii,
                    "rfc1459-strict" => CaseMapping::Strict,
                    "rfc7613" | "precis" => CaseMapping::Unicode,
                    _ => CaseMapping::Rfc1459,
                }
            }
            "NETWORK" => self.network = Some(value).filter(|name| !name.is_empty()),
            "CHANTYPES" => self.channel_types = value,
            "STATUSMSG" => self.status_targets = value,
            "PREFIX" => {
                let (modes, signs) = value
                    .strip_prefix('(')
                    .and_then(|value| value.split_once(')'))
                    .unwrap_or_default();
                self.members = modes.chars().zip(signs.chars()).collect();
            }
            "CHANMODES" => {
                let mut groups = value.split(',').map(String::from);
                self.modes = std::array::from_fn(|_| groups.next().unwrap_or_default());
            }
            "NICKLEN" => self.nick_length = value.parse().ok().filter(|length| *length > 0),
            "LINELEN" => {
                self.line_length =
                    value.parse().ok().filter(|length| *length >= 512).unwrap_or(512);
            }
            "CHATHISTORY" | "draft/CHATHISTORY" => {
                self.history = value.parse().ok().filter(|count| *count > 0);
            }
            "BOUNCER_NETID" => self.bouncer_network = Some(value).filter(|id| !id.is_empty()),
            "soju.im/SAFERATE" => self.has_safe_rate = true,
            _ => {}
        }
        self.case != old
    }

    pub fn is_channel(&self, name: &str) -> bool {
        name.starts_with(|first| self.channel_types.contains(first))
    }

    /// Returns the channel of a target such as `@#rust`, which only the operators receive.
    pub fn channel_of<'a>(&self, target: &'a str) -> Option<&'a str> {
        let name = target.trim_start_matches(|sign| self.status_targets.contains(sign));
        [target, name].into_iter().find(|name| self.is_channel(name))
    }

    /// Splits an item of the list of names into the signs of the member and the rest.
    pub fn member<'a>(&self, item: &'a str) -> (&'a str, &'a str) {
        let is_sign = |character| self.members.iter().any(|(_, sign)| *sign == character);
        item.split_at(item.find(|character| !is_sign(character)).unwrap_or(item.len()))
    }

    /// Returns the sign for a mode of a member.
    pub fn sign(&self, mode: char) -> Option<char> {
        self.members.iter().find(|(own, _)| *own == mode).map(|(_, sign)| *sign)
    }

    /// Adds or removes a sign. The highest one is always the first.
    pub fn with_sign(&self, signs: &str, sign: char, is_set: bool) -> String {
        let has = |own: char| if own == sign { is_set } else { signs.contains(own) };
        self.members.iter().map(|(_, own)| *own).filter(|own| has(*own)).collect()
    }

    pub fn parameter(&self, mode: char) -> Parameter {
        let [lists, always, when_set, _] = &self.modes;
        if self.sign(mode).is_some() || lists.contains(mode) || always.contains(mode) {
            Parameter::Always
        } else if when_set.contains(mode) {
            Parameter::WhenSet
        } else {
            Parameter::Never
        }
    }
}

/// Replaces `\x20` and similar codes.
fn unescaped(value: &str) -> String {
    let mut parts = value.split("\\x");
    let mut text = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        match part.get(..2).and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(code) if code.is_ascii() => {
                text.push(char::from(code));
                text.push_str(&part[2..]);
            }
            _ => {
                text.push_str("\\x");
                text.push_str(part);
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn server(items: &str) -> Server {
        let mut server = Server::default();
        for item in items.split(' ') {
            server.read(item);
        }
        server
    }

    #[test]
    fn names_are_compared_by_the_rule_of_the_server() {
        let is_same = |case: CaseMapping, one, other| case.is_same(one, other);
        assert!(is_same(CaseMapping::Rfc1459, "Ada[~]", "ada{^}"));
        assert!(
            !is_same(CaseMapping::Strict, "a~", "a^") && is_same(CaseMapping::Strict, "[", "{")
        );
        assert!(!is_same(CaseMapping::Ascii, "[", "{") && is_same(CaseMapping::Ascii, "A", "a"));
        assert!(!is_same(CaseMapping::Ascii, "\u{c9}", "\u{e9}"));
        assert!(is_same(CaseMapping::Unicode, "\u{c9}", "\u{e9}"));
    }

    #[test]
    fn the_server_announces_its_properties() {
        let mut server = server(
            "CASEMAPPING=ascii NETWORK=Example\\x20Net CHANTYPES=#! PREFIX=(qov)~@+ STATUSMSG=@+ \
             CHANMODES=b,k,l,mn NICKLEN=16 LINELEN=2048 CHATHISTORY=0 BOUNCER_NETID=7 \
             soju.im/SAFERATE",
        );
        assert_eq!(server.network.as_deref(), Some("Example Net"));
        assert!(server.is_channel("!a") && !server.is_channel("&a") && !server.is_channel(""));
        assert_eq!(server.channel_of("@+#a"), Some("#a"));
        assert_eq!(server.channel_of("@ada"), None);
        assert_eq!(server.member("~@ada"), ("~@", "ada"));
        assert_eq!(server.with_sign("+", '@', true), "@+");
        assert_eq!(server.with_sign("@+", '@', false), "+");
        assert_eq!(
            ['b', 'o', 'k', 'l', 'm', 'z'].map(|mode| server.parameter(mode)),
            [
                Parameter::Always,
                Parameter::Always,
                Parameter::Always,
                Parameter::WhenSet,
                Parameter::Never,
                Parameter::Never,
            ]
        );
        assert_eq!(
            (server.nick_length, server.line_length, server.history),
            (Some(16), 2048, None)
        );
        assert_eq!(server.bouncer_network.as_deref(), Some("7"));
        assert!(server.has_safe_rate);
        assert!(server.read("CASEMAPPING=rfc1459") && !server.read("CASEMAPPING"));
    }

    #[test]
    fn a_channel_type_that_is_also_a_status_sign_is_a_channel() {
        let server = server("CHANTYPES=#+ STATUSMSG=+");
        assert_eq!(server.channel_of("+rust"), Some("+rust"));
        assert_eq!(server.channel_of("+#rust"), Some("+#rust"));
    }

    proptest! {
        #[test]
        fn no_property_causes_a_panic(items in "([A-Z]{1,9}|PREFIX|CHANMODES|CHANTYPES)=(\\\\x)?\\PC{0,9}",
            text in "\\PC{0,9}", mode: char)
        {
            let server = server(&items);
            let _ = (server.channel_of(&text), server.member(&text), server.parameter(mode));
        }
    }
}
