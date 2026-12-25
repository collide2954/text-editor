use std::fmt;

use serde::{Deserialize, Serialize};

/// The form of the bytes, which come first in them.
const FORM: u8 = 1;

/// What Telegram gave to the user for programs of their own.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub api_id: i32,
    pub api_hash: String,
}

/// The key of a session, in the form of the connection that made it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session(pub Vec<u8>);

/// All that the store of the system keeps for the program.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secrets {
    pub identity: Identity,
    pub session: Session,
}

// A message about an error can show these values by accident.
impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Identity(hidden)")
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Session(hidden)")
    }
}

impl Secrets {
    pub fn to_bytes(&self) -> Vec<u8> {
        postcard::to_extend(self, vec![FORM]).unwrap_or_default()
    }

    /// Reads the bytes of this version of the program.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (&form, rest) = bytes.split_first()?;
        (form == FORM).then(|| postcard::from_bytes(rest).ok()).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secrets() -> Secrets {
        let identity = Identity { api_id: 12345, api_hash: "0123456789abcdef".repeat(2) };
        Secrets { identity, session: Session(vec![7; 5 * 280]) }
    }

    #[test]
    fn the_secrets_come_back_from_their_bytes() {
        let bytes = secrets().to_bytes();
        assert_eq!(Secrets::from_bytes(&bytes), Some(secrets()));
        for broken in [&[][..], &bytes[1..], &bytes[..bytes.len() - 1], &[2]] {
            assert_eq!(Secrets::from_bytes(broken), None);
        }
    }

    #[test]
    fn the_keys_of_five_data_centers_fit_into_an_entry_of_windows() {
        assert!(secrets().to_bytes().len() <= 5 * 512);
    }

    #[test]
    fn no_debug_text_shows_a_secret() {
        let text = format!("{:?}", secrets());
        assert_eq!(text, "Secrets { identity: Identity(hidden), session: Session(hidden) }");
    }
}
