//! The sign-in of the user. The key that lasts is only in the keyring of the system.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use text_editor_interface::http::{Request, Response, Url};
use text_editor_interface::{Call, Calls, Outcome, Secret};
use tokio::sync::{Notify, oneshot};
use tokio::time::Instant;
use url::form_urlencoded::Serializer;

use crate::api::{Api, Area, Failure};
use crate::model::{self, Reason, Tokens};
use crate::sign_in::Attempt;

/// The name of the entry in the keyring.
const ENTRY: &str = "refresh-token";
/// The file with the client ID, which is not a secret.
const CLIENT: &str = "client-id";
/// The time before the end of a token in which it is not used any more.
const MARGIN: u64 = 60;

/// The client ID of the app of the user, and the tokens.
#[derive(Debug, Default)]
pub struct Account {
    is_loaded: Cell<bool>,
    client: RefCell<Option<String>>,
    /// The token that gets new ones for the requests. It lasts for 180 days.
    refresh: RefCell<Option<Secret>>,
    /// The token for the requests, which lasts for an hour, and its end.
    access: RefCell<Option<(Secret, Instant)>>,
    /// The reason why the user has to sign in again.
    problem: RefCell<Option<Failure>>,
    waiting: RefCell<Vec<oneshot::Sender<Result<Secret, Failure>>>>,
    wanted: Notify,
}

/// Returns the client ID in an answer of the user.
pub fn client_id(text: &str) -> Option<String> {
    let text = text.trim();
    let is_id = text.len() == 32 && text.bytes().all(|c| c.is_ascii_alphanumeric());
    is_id.then(|| text.to_owned())
}

impl Account {
    pub fn client(&self) -> Option<String> {
        self.client.borrow().clone()
    }

    pub fn is_signed_in(&self) -> bool {
        self.refresh.borrow().is_some() && self.problem.borrow().is_none()
    }

    pub fn problem(&self) -> Option<Failure> {
        self.problem.borrow().clone()
    }

    /// Reads the client ID and the key once.
    pub async fn load(&self, calls: &Calls) -> Result<(), String> {
        if self.is_loaded.get() {
            return Ok(());
        }
        let client = calls.call(Call::Load { name: CLIENT.into() }).await?;
        let key = calls.call(Call::LoadSecret { name: ENTRY.into() }).await?;
        // Another command can have done the same during the wait, and the user can have signed in.
        if self.is_loaded.replace(true) {
            return Ok(());
        }
        if let Outcome::Loaded(Some(content)) = client {
            self.client.replace(str::from_utf8(&content).ok().and_then(client_id));
        }
        if let Outcome::Secret(Some(key)) = key {
            self.refresh.replace(String::from_utf8(key).ok().map(Secret));
        }
        Ok(())
    }

    /// Stores another client ID. The old key belongs to the old one.
    pub async fn set_client(&self, calls: &Calls, client: String) -> Result<(), String> {
        let content = format!("{client}\n").into_bytes();
        calls.call(Call::Save { name: CLIENT.into(), content }).await?;
        if self.client.replace(Some(client.clone())) != Some(client) {
            self.forget(calls).await?;
        }
        self.problem.replace(None);
        Ok(())
    }

    /// Deletes the key from the keyring and from memory.
    pub async fn forget(&self, calls: &Calls) -> Result<(), String> {
        self.refresh.replace(None);
        self.access.replace(None);
        self.problem.replace(None);
        calls.call(Call::DeleteSecret { name: ENTRY.into() }).await.map(drop)
    }

    /// Returns a token for a request. A new one comes from [`renew`], which continues if the caller
    /// drops the future.
    pub async fn token(&self) -> Result<Secret, Failure> {
        if let Some((token, end)) = &*self.access.borrow()
            && *end > Instant::now()
        {
            return Ok(token.clone());
        }
        let (sender, token) = oneshot::channel();
        self.waiting.borrow_mut().push(sender);
        self.wanted.notify_one();
        token.await.unwrap_or(Err(Failure::SignedOut))
    }

    /// Forgets a token that Spotify does not accept any more.
    pub fn forget_token(&self, token: &Secret) {
        self.access.borrow_mut().take_if(|(own, _)| own == token);
    }

    /// Stores new tokens. The new key replaces the old one, which does not work any more.
    async fn store(&self, calls: &Calls, tokens: Tokens) -> Result<Secret, String> {
        let time = Duration::from_secs(tokens.expires_in.saturating_sub(MARGIN).min(24 * 60 * 60));
        let access = Secret(tokens.access_token);
        self.access.replace(Some((access.clone(), Instant::now() + time)));
        self.problem.replace(None);
        if let Some(refresh) = tokens.refresh_token {
            let value = refresh.clone().into_bytes();
            self.refresh.replace(Some(Secret(refresh)));
            calls.call(Call::SaveSecret { name: ENTRY.into(), value }).await?;
        }
        Ok(access)
    }
}

/// Requests a new token whenever one is missing. This work never stops in the middle, because Spotify can
/// replace the key with each answer, and the old one is lost then.
pub async fn renew(api: &Api) {
    let account = &api.account;
    loop {
        account.wanted.notified().await;
        while !account.waiting.borrow().is_empty() {
            let token = renewed(api).await;
            for sender in account.waiting.take() {
                let _ = sender.send(token.clone());
            }
        }
    }
}

async fn renewed(api: &Api) -> Result<Secret, Failure> {
    let account = &api.account;
    let (client, key) = (account.client(), account.refresh.borrow().clone());
    let (Some(client), Some(key)) = (client, key) else {
        return Err(Failure::SignedOut);
    };
    if let Some(problem) = account.problem() {
        return Err(problem);
    }
    let form =
        [("grant_type", "refresh_token"), ("refresh_token", &*key.0), ("client_id", &*client)];
    let answer = post(api, &form).await?;
    // The user has signed out or has signed in again during the request.
    if account.refresh.borrow().as_ref() != Some(&key) {
        return Err(Failure::SignedOut);
    }
    match tokens(&answer) {
        Ok(tokens) => account.store(&api.calls, tokens).await.map_err(Failure::Other),
        Err(failure) => {
            if failure == Failure::Ended {
                // The entry stays in the keyring if this fails, but Spotify does not accept it.
                let _ = account.forget(&api.calls).await;
            }
            if matches!(failure, Failure::Ended | Failure::WrongClient) {
                account.problem.replace(Some(failure.clone()));
            }
            Err(failure)
        }
    }
}

/// Completes a sign-in with the code from the browser.
pub async fn finish(api: &Api, attempt: &Attempt, code: &Secret) -> Result<(), String> {
    let account = &api.account;
    let client = account.client().ok_or("The client ID is missing")?;
    let form = [
        ("grant_type", "authorization_code"),
        ("code", &*code.0),
        ("redirect_uri", attempt.redirect()),
        ("client_id", &*client),
        ("code_verifier", attempt.verifier()),
    ];
    let answer = post(api, &form).await.map_err(|failure| failure.to_string())?;
    let tokens = tokens(&answer).map_err(|failure| match failure {
        // The code is valid for a short time.
        Failure::Ended => "Spotify does not accept the code any more".into(),
        failure => failure.to_string(),
    })?;
    if tokens.refresh_token.is_none() {
        return Err("The answer of Spotify lacks the key for later".into());
    }
    if let Err(reason) = account.store(&api.calls, tokens).await {
        // Without the keyring, the sign-in would end with the window.
        let _ = account.forget(&api.calls).await;
        return Err(reason);
    }
    Ok(())
}

async fn post(api: &Api, form: &[(&str, &str)]) -> Result<Response, Failure> {
    let mut url: Url = api.servers.accounts.clone();
    url.set_path("api/token");
    let body = Serializer::new(String::new()).extend_pairs(form).finish();
    let request = Request::new("POST", url)
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body);
    api.exchange(Area::Tokens, &request).await
}

fn tokens(answer: &Response) -> Result<Tokens, Failure> {
    if answer.is_success() {
        return model::tokens(&answer.body).map_err(Failure::Other);
    }
    let Reason { code, message } = model::reason(&answer.body);
    Err(match (answer.code, code.as_str()) {
        (_, "invalid_grant") => Failure::Ended,
        (_, "invalid_client" | "unauthorized_client") => Failure::WrongClient,
        (500.., _) => Failure::Broken(answer.code),
        (code, _) => Failure::Other(format!("Spotify answered with the error {code}: {message}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_id_has_32_letters_and_digits() {
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(client_id(&format!(" {id}\n")).as_deref(), Some(id));
        for wrong in ["", "0123", &id[1..], &format!("{id}0"), "0123456789abcdef0123456789abcde/"] {
            assert_eq!(client_id(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn no_debug_text_shows_a_token() {
        let account = Account::default();
        account.refresh.replace(Some(Secret("key-1".into())));
        account.access.replace(Some((Secret("key-2".into()), Instant::now())));
        assert!(!format!("{account:?}").contains("key-"));
    }
}
