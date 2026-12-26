//! The settings of a network. The password is not one of them.

use std::fmt;
use std::str::FromStr;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

const TLS_PORT: u16 = 6697;
const PLAIN_PORT: u16 = 6667;

/// The SHA-256 digest of a certificate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Fingerprint(pub [u8; 32]);

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, byte) in self.0.iter().enumerate() {
            let mark = if index == 0 { "" } else { ":" };
            write!(f, "{mark}{byte:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for Fingerprint {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = || format!("\"{text}\" is not the SHA-256 fingerprint of a certificate");
        let mut bytes = [0; 32];
        let mut digits = text.split(':');
        for byte in &mut bytes {
            let pair = digits.next().filter(|pair| pair.len() == 2).ok_or_else(wrong)?;
            *byte = u8::from_str_radix(pair, 16).map_err(|_| wrong())?;
        }
        if digits.next().is_some() { Err(wrong()) } else { Ok(Self(bytes)) }
    }
}

impl TryFrom<String> for Fingerprint {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<Fingerprint> for String {
    fn from(fingerprint: Fingerprint) -> Self {
        fingerprint.to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// The name in the list of the networks, which no other network has.
    pub name: String,
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub tls: bool,
    /// A certificate that is trusted although it is not valid, such as one that the owner of a
    /// bouncer has made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate: Option<Fingerprint>,
    pub nick: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub real_name: Option<String>,
    /// The name of the account. For a bouncer, this can be `user/network`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    /// Whether the keyring has a password for the login, or for the server without one.
    #[serde(
        default,
        rename = "password",
        deserialize_with = "read_has_password",
        skip_serializing_if = "is_no"
    )]
    pub has_password: bool,
    /// The channels to join. A bouncer stores them itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<String>,
}

/// Reads whether there is a password. The usual message for a wrong type shows the value, which can
/// be the password itself.
fn read_has_password<'de, D: Deserializer<'de>>(value: D) -> Result<bool, D::Error> {
    bool::deserialize(value).map_err(|_| {
        D::Error::custom("`password` is only true or false, because the keyring holds the password")
    })
}

const fn yes() -> bool {
    true
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde requires the reference")]
const fn is_yes(value: &bool) -> bool {
    *value
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde requires the reference")]
const fn is_no(value: &bool) -> bool {
    !*value
}

impl Settings {
    pub fn new(name: &str, host: &str, nick: &str) -> Self {
        Self {
            name: name.into(),
            host: host.into(),
            port: None,
            tls: true,
            certificate: None,
            nick: nick.into(),
            real_name: None,
            login: None,
            has_password: false,
            channels: Vec::new(),
        }
    }

    /// Returns the port, or the common one for the kind of the connection.
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(if self.tls { TLS_PORT } else { PLAIN_PORT })
    }

    /// Returns the name of the password in the keyring. It contains the server, so that no server
    /// receives the password of another one after a change of the settings.
    pub fn account(&self) -> String {
        format!("{}@{}", self.login.as_deref().unwrap_or_default(), self.host)
    }
}

/// Reads a server in the form `host`, `host:port`, or `[address]:port` for IPv6.
pub(crate) fn read_server(text: &str) -> Option<(String, Option<u16>)> {
    let (host, port) = match text.strip_prefix('[') {
        Some(text) => {
            let (host, rest) = text.split_once(']')?;
            (host, if rest.is_empty() { None } else { Some(rest.strip_prefix(':')?) })
        }
        None if text.matches(':').count() > 1 => (text, None),
        None => text.split_once(':').map_or((text, None), |(host, port)| (host, Some(port))),
    };
    let is_valid =
        !host.is_empty() && host.chars().all(|c| c.is_alphanumeric() || "-._:%".contains(c));
    let port = match port {
        Some(port) => Some(port.parse().ok().filter(|port| *port > 0)?),
        None => None,
    };
    is_valid.then(|| (host.into(), port))
}

/// Whether servers can accept a nick. The exact rule depends on the server.
pub(crate) fn is_nick(text: &str) -> bool {
    let is_wrong = |c: char| c.is_whitespace() || c.is_control() || "!@:,*?.".contains(c);
    !text.is_empty()
        && !text.contains(is_wrong)
        && !text.starts_with(|c: char| c.is_ascii_digit() || "#&+-$~%".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_has_an_optional_port() {
        let host = |host: &str, port| Some((host.to_owned(), port));
        assert_eq!(read_server("irc.example.org"), host("irc.example.org", None));
        assert_eq!(read_server("irc.example.org:7000"), host("irc.example.org", Some(7000)));
        assert_eq!(read_server("[::1]:7000"), host("::1", Some(7000)));
        assert_eq!(read_server("[::1]"), host("::1", None));
        assert_eq!(read_server("::1"), host("::1", None));
        for text in ["", ":1", "a b", "a:0", "a:70000", "a:", "[::1", "[::1]7", "https://a"] {
            assert_eq!(read_server(text), None, "{text}");
        }
    }

    #[test]
    fn a_nick_has_no_character_of_the_protocol() {
        assert!(["ada", "[ada]", "\u{e9}va", "a-1"].into_iter().all(is_nick));
        assert!(!["", "a b", "#a", "1a", "a!b", "a\n", ":a", "a.b"].into_iter().any(is_nick));
    }

    #[test]
    fn a_fingerprint_is_the_same_after_it_was_written() {
        let fingerprint =
            Fingerprint(std::array::from_fn(|index| u8::try_from(index).unwrap() * 8));
        let text = fingerprint.to_string();
        assert!(text.starts_with("00:08:10:") && text.len() == 95);
        assert_eq!(text.parse(), Ok(fingerprint));
        for wrong in ["", "00", "xx:00", &format!("{text}:00"), &text.replace(':', "")] {
            assert!(wrong.parse::<Fingerprint>().is_err());
        }
    }

    #[test]
    fn only_the_settings_of_the_user_are_in_the_file() {
        let settings = Settings::new("Example", "irc.example.org", "ada");
        let text = toml_edit::ser::to_string(&settings).unwrap();
        assert_eq!(text, "name = \"Example\"\nhost = \"irc.example.org\"\nnick = \"ada\"\n");
        assert_eq!(toml_edit::de::from_str(&text).ok(), Some(settings));
        let settings = Settings {
            port: Some(7000),
            tls: false,
            certificate: Some(Fingerprint([1; 32])),
            real_name: Some("Ada".into()),
            login: Some("ada/example".into()),
            has_password: true,
            channels: vec!["#rust".into()],
            ..Settings::new("Example", "irc.example.org", "ada")
        };
        let text = toml_edit::ser::to_string(&settings).unwrap();
        assert!(text.contains("password = true"));
        assert_eq!(toml_edit::de::from_str(&text).ok(), Some(settings));
    }
}
