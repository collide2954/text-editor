//! The real store of the system, with an entry of its own. On Linux it needs a Secret Service, which
//! can ask the user for a password, so the test runs only on request there.

use text_editor_telegram::{Identity, Kept, Keyring, Secrets, Session, Vault};

#[test]
#[cfg_attr(unix, ignore = "it needs a Secret Service")]
fn the_store_of_the_system_keeps_the_secrets_until_they_are_deleted() {
    let vault = Keyring::new(&format!("text-editor-telegram-test-{}", std::process::id()));
    assert_eq!(vault.load().unwrap(), Kept::Nothing);
    let secrets = |byte| Secrets {
        identity: Identity { api_id: 1, api_hash: "made up".into() },
        session: Session(vec![byte; 5 * 280]),
    };
    for byte in [1, 2] {
        vault.save(&secrets(byte)).unwrap();
        assert_eq!(vault.load().unwrap(), Kept::Secrets(secrets(byte)));
    }
    vault.delete().unwrap();
    assert_eq!(vault.load().unwrap(), Kept::Nothing);
    vault.delete().unwrap();
}
