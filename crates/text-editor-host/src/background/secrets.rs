use std::collections::HashMap;
use std::sync::Arc;

use keyring_core::api::CredentialStoreApi;
use keyring_core::{Entry, Error};
use text_editor_interface::{Call, Outcome, Problem};

use super::services::wrong;

/// The secrets of one plugin in the keyring of the system. On Linux, this is the Secret Service, such
/// as the GNOME keyring. On Windows, it is the Credential Manager.
#[derive(Debug)]
pub struct Secrets {
    service: String,
    #[cfg_attr(windows, expect(dead_code, reason = "an entry on Windows does not have a label"))]
    label: String,
}

impl Secrets {
    pub fn new(plugin: &str, name: &str) -> Self {
        Self { service: format!("text-editor-{plugin}"), label: format!("{name} in text-editor") }
    }

    #[cfg(unix)]
    fn entry(&self, name: &str) -> Result<Entry, Error> {
        let store: Arc<dyn CredentialStoreApi + Send + Sync> =
            zbus_secret_service_keyring_store::Store::new()?;
        let label = HashMap::from([("label", self.label.as_str())]);
        store.build(&self.service, name, Some(&label))
    }

    /// Without `Local`, Windows can synchronize the entry to other computers of the user.
    #[cfg(windows)]
    fn entry(&self, name: &str) -> Result<Entry, Error> {
        let store: Arc<dyn CredentialStoreApi + Send + Sync> =
            windows_native_keyring_store::Store::new()?;
        let place = HashMap::from([("persistence", "Local")]);
        store.build(&self.service, name, Some(&place))
    }

    pub fn answer(&self, call: &Call) -> Result<Outcome, Problem> {
        let result = match call {
            Call::LoadSecret { name } => {
                match self.entry(name).and_then(|entry| entry.get_secret()) {
                    Err(Error::NoEntry) => Ok(Outcome::Secret(None)),
                    result => result.map(|secret| Outcome::Secret(Some(secret))),
                }
            }
            Call::SaveSecret { name, value } => {
                let saved = self.entry(name).and_then(|entry| entry.set_secret(value));
                saved.map(|()| Outcome::Done)
            }
            Call::DeleteSecret { name } => {
                match self.entry(name).and_then(|entry| entry.delete_credential()) {
                    Ok(()) | Err(Error::NoEntry) => Ok(Outcome::Done),
                    Err(error) => Err(error),
                }
            }
            _ => return wrong(),
        };
        // Only the text of the error, because its fields can contain the secret.
        result.map_err(|error| {
            Problem::Failed(format!("The keyring of the system returned an error. {error}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On Linux, this needs a Secret Service, which can request a password from the user.
    #[test]
    #[cfg_attr(unix, ignore = "it needs a Secret Service")]
    fn a_secret_stays_in_the_keyring_until_it_is_deleted() {
        let secrets = Secrets::new(&format!("test-{}", std::process::id()), "A test");
        let name = || "session".to_owned();
        let load = || secrets.answer(&Call::LoadSecret { name: name() }).unwrap();
        let delete = || secrets.answer(&Call::DeleteSecret { name: name() }).unwrap();
        delete();
        assert_eq!(load(), Outcome::Secret(None));
        // The keys of a chat client have about this size, and Windows allows 2560 bytes.
        for value in [vec![0; 1400], b"other".to_vec()] {
            secrets.answer(&Call::SaveSecret { name: name(), value: value.clone() }).unwrap();
            assert_eq!(load(), Outcome::Secret(Some(value)));
        }
        let other = secrets.answer(&Call::LoadSecret { name: "other".into() }).unwrap();
        assert_eq!(other, Outcome::Secret(None));
        assert_eq!((delete(), load()), (Outcome::Done, Outcome::Secret(None)));
    }
}
