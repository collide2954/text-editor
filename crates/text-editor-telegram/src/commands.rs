use std::sync::Arc;

use text_editor_telegram_protocol::chats_with_news;

use crate::account::Account;
use crate::clock::Clock;
use crate::secrets::Secrets;
use crate::sign_in::{DAMAGED, sign_out, with};
use crate::telegram::{Connect, Failure, Telegram};
use crate::vault::{Kept, Vault};

/// Asks Telegram for the list of chats, and says only how many there are. It changes nothing at
/// Telegram.
pub async fn check(
    connect: &impl Connect,
    vault: &Arc<impl Vault>,
    clock: &Clock,
) -> Result<String, String> {
    let explain = |failure: Failure| failure.to_string();
    let Secrets { identity, session } = match with(vault, Vault::load).await? {
        Kept::Secrets(secrets) => secrets,
        Kept::Nothing => return Err(explain(Failure::SignedOut)),
        Kept::Damaged => return Err(DAMAGED.into()),
    };
    let telegram = connect.connect(&identity, Some(&session)).map_err(explain)?;
    let mut account = Account::default();
    account.load(telegram.list().await.map_err(explain)?);
    let chats = account.chats(clock);
    let muted = chats.iter().filter(|chat| chat.is_muted).count();
    let news = chats_with_news(&chats);
    let all = chats.len();
    Ok(format!(
        "Signed in. {all} chats, {muted} muted, {news} with new messages that {} not muted.",
        if news == 1 { "is" } else { "are" }
    ))
}

/// Signs out, and also deletes an entry that nobody can use any more.
pub async fn leave(connect: &impl Connect, vault: &Arc<impl Vault>) -> Result<String, String> {
    let end = match with(vault, Vault::load).await? {
        Kept::Nothing => return Ok("Nobody is signed in.".into()),
        Kept::Damaged => {
            with(vault, Vault::delete).await?;
            return Ok(DAMAGED.into());
        }
        Kept::Secrets(Secrets { identity, session }) => {
            match connect.connect(&identity, Some(&session)) {
                Ok(telegram) => sign_out(&telegram, vault).await,
                Err(Failure::SignedOut) => {
                    with(vault, Vault::delete).await.map_err(Failure::Broken)
                }
                Err(failure) => Err(failure),
            }
        }
    };
    end.map(|()| "You are signed out.".into()).map_err(|failure| failure.to_string())
}
