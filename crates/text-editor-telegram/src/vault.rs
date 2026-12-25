use std::collections::HashMap;
use std::sync::Arc;

use keyring_core::api::CredentialStoreApi;
use keyring_core::{Entry, Error};

use crate::secrets::Secrets;

/// What is in the store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Kept {
    #[default]
    Nothing,
    /// This version of the program cannot read the entry.
    Damaged,
    Secrets(Secrets),
}

/// The place for the secrets. An error is a sentence for the user, without any secret in it.
pub trait Vault: Send + Sync + 'static {
    fn load(&self) -> Result<Kept, String>;
    fn save(&self, secrets: &Secrets) -> Result<(), String>;
    /// It is no error when there is nothing to delete.
    fn delete(&self) -> Result<(), String>;
}

/// The store for secrets of the system: the Secret Service on Linux, such as the keyring of
/// `GNOME`, and the Credential Manager on Windows.
#[derive(Debug)]
pub struct Keyring {
    service: String,
}

const USER: &str = "session";

impl Default for Keyring {
    fn default() -> Self {
        Self::new("text-editor-telegram")
    }
}

impl Keyring {
    /// Takes the name of the entry.
    pub fn new(service: &str) -> Self {
        Self { service: service.into() }
    }

    #[cfg(unix)]
    fn entry(&self) -> Result<Entry, Error> {
        let store: Arc<dyn CredentialStoreApi + Send + Sync> =
            zbus_secret_service_keyring_store::Store::new()?;
        let label = HashMap::from([("label", "Telegram in text-editor")]);
        store.build(&self.service, USER, Some(&label))
    }

    /// Without `Local`, Windows can copy the entry to other computers of the user.
    #[cfg(windows)]
    fn entry(&self) -> Result<Entry, Error> {
        let store: Arc<dyn CredentialStoreApi + Send + Sync> =
            windows_native_keyring_store::Store::new()?;
        let place = HashMap::from([("persistence", "Local")]);
        store.build(&self.service, USER, Some(&place))
    }
}

/// The text of an error can never hold the secret, but its fields can.
fn explain(error: &Error) -> String {
    format!("The store for secrets of the system says: {error}")
}

impl Vault for Keyring {
    fn load(&self) -> Result<Kept, String> {
        match self.entry().and_then(|entry| entry.get_secret()) {
            Ok(bytes) => Ok(Secrets::from_bytes(&bytes).map_or(Kept::Damaged, Kept::Secrets)),
            Err(Error::NoEntry) => Ok(Kept::Nothing),
            Err(error) => Err(explain(&error)),
        }
    }

    fn save(&self, secrets: &Secrets) -> Result<(), String> {
        let saved = self.entry().and_then(|entry| entry.set_secret(&secrets.to_bytes()));
        saved.map_err(|error| explain(&error))
    }

    fn delete(&self) -> Result<(), String> {
        match self.entry().and_then(|entry| entry.delete_credential()) {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(explain(&error)),
        }
    }
}
