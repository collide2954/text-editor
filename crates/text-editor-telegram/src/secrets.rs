//! The secrets of the user in the keyring of the system.

use std::fmt;

use serde::{Deserialize, Serialize};
use text_editor_interface::{Call, Calls, Outcome};

/// The name of the entry in the keyring.
const ENTRY: &str = "session";

/// The version of the format, which is the first byte.
const FORM: u8 = 1;

/// The `api_id` and the `api_hash` of the user.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub api_id: i32,
    pub api_hash: String,
}

/// The keys of a session, in the format of the connection.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session(pub Vec<u8>);

/// The content of the entry in the keyring.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secrets {
    pub identity: Identity,
    pub session: Session,
}

// An error message could contain these values by accident.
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

    /// Returns `None` if the bytes have another format.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (&form, rest) = bytes.split_first()?;
        (form == FORM).then(|| postcard::from_bytes(rest).ok()).flatten()
    }
}

/// The content of the keyring.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Kept {
    #[default]
    Nothing,
    /// The entry has another format.
    Damaged,
    Secrets(Secrets),
}

/// Reads the entry of the keyring. As in the other functions, an error is a message for the user
/// without a secret.
pub async fn load(calls: &Calls) -> Result<Kept, String> {
    match calls.call(Call::LoadSecret { name: ENTRY.into() }).await? {
        Outcome::Secret(Some(bytes)) => {
            Ok(Secrets::from_bytes(&bytes).map_or(Kept::Damaged, Kept::Secrets))
        }
        _ => Ok(Kept::Nothing),
    }
}

pub async fn save(calls: &Calls, secrets: &Secrets) -> Result<(), String> {
    let value = secrets.to_bytes();
    calls.call(Call::SaveSecret { name: ENTRY.into(), value }).await.map(drop)
}

/// Succeeds if there is no entry.
pub async fn delete(calls: &Calls) -> Result<(), String> {
    calls.call(Call::DeleteSecret { name: ENTRY.into() }).await.map(drop)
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
