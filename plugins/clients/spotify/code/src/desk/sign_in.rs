//! The commands and the end of the sign-in.

use std::pin::pin;
use std::time::Duration;

use text_editor_interface::{Answer, Form, FromPlugin, Secret};
use tokio::select;
use tokio::time::timeout;

use super::Desk;
use crate::account;
use crate::redirect::Listener;
use crate::sign_in::{Attempt, PORT, Refusal};
use crate::view::{SETUP, Step};

/// The time that the user has in the browser.
const TIME: Duration = Duration::from_mins(15);

impl Desk {
    fn set_step(&self, step: Step) {
        self.step.replace(step);
        self.draw(SETUP);
    }

    /// Stops to wait for the browser.
    pub(super) fn stop_browser(&self) {
        self.attempt.replace(None);
        self.listener.replace(None);
        self.pasted.replace(None);
        self.browsing.notify_one();
    }

    pub(super) async fn enter_client(&self) -> Result<(), String> {
        let initial = self.api.account.client().unwrap_or_default();
        let form = Form::Text { initial };
        let answer = self.questions.ask("Client ID: ".into(), form).await;
        let Some(Answer::Text(text)) = answer else { return Ok(()) };
        let client = account::client_id(&text).ok_or("A client ID has 32 letters and digits")?;
        self.stop_browser();
        self.api.account.set_client(&self.api.calls, client).await?;
        self.clear();
        self.set_step(Step::SignedOut);
        Ok(())
    }

    /// Opens the page of Spotify, and waits for the return of the browser.
    pub(super) async fn sign_in(&self) -> Result<(), String> {
        let client = self.api.account.client().ok_or("Enter the client ID first with i")?;
        self.stop_browser();
        // The old listener can still have the port for a moment.
        tokio::task::yield_now().await;
        let listener = Listener::open().await.ok();
        let port = listener.as_ref().map_or(PORT, |listener| listener.port);
        let attempt = Attempt::new(port)?;
        let page = attempt.page(&self.api.servers.accounts, &client);
        self.attempt.replace(Some(attempt));
        self.set_step(Step::Browser { returns: listener.is_some() });
        self.listener.replace(listener);
        self.browsing.notify_one();
        self.tell(FromPlugin::Browse(page));
        Ok(())
    }

    /// Completes the sign-in with the address that the browser shows, for a browser that cannot reach
    /// this computer.
    pub(super) async fn paste_address(&self) -> Result<(), String> {
        if self.attempt.borrow().is_none() {
            return Err("Start the sign-in first with s".into());
        }
        // The address has a code for the account, so it does not go into the history.
        let answer = self.questions.ask("Address of the last page: ".into(), Form::Hidden).await;
        let Some(Answer::Hidden(address)) = answer else { return Ok(()) };
        let (code, redirect) = {
            let attempt = self.attempt.borrow();
            let attempt = attempt.as_ref().ok_or("The sign-in is over")?;
            (attempt.read(&address), attempt.redirect().to_owned())
        };
        let code = match code {
            Ok(code) => Ok(code),
            Err(Refusal::Denied(reason)) => Err(reason),
            Err(Refusal::Stranger) => {
                return Err(format!(
                    "This is not the address of this sign-in. It starts with {redirect}"
                ));
            }
        };
        // The loop below completes the sign-in, because the next command ends this one.
        self.pasted.replace(Some(code));
        self.browsing.notify_one();
        Ok(())
    }

    /// Waits for the code of each sign-in, and completes it.
    pub(super) async fn await_code(&self) {
        loop {
            let attempt = self.attempt.borrow().clone();
            let Some(attempt) = attempt else {
                self.browsing.notified().await;
                continue;
            };
            let listener = self.listener.take();
            let code = self.code(listener.as_ref(), &attempt).await;
            // The address does not answer any more.
            drop(listener);
            if let Some(code) = code {
                self.complete(&attempt, code).await;
            }
        }
    }

    /// Waits for the code from the browser or from the user. Returns `None` if the sign-in is over.
    async fn code(
        &self,
        listener: Option<&Listener>,
        attempt: &Attempt,
    ) -> Option<Result<Secret, String>> {
        let browser = async {
            match listener {
                Some(listener) => listener.wait(attempt).await,
                None => std::future::pending().await,
            }
        };
        let mut browser = pin!(timeout(TIME, browser));
        loop {
            select! {
                biased;
                () = self.browsing.notified() => {
                    if self.attempt.borrow().as_ref() != Some(attempt) {
                        return None;
                    }
                    if let Some(code) = self.pasted.take() {
                        return Some(code);
                    }
                }
                code = &mut browser => {
                    let late = |_| Err("The browser did not return in time".into());
                    return Some(code.unwrap_or_else(late));
                }
            }
        }
    }

    /// Ends the sign-in with the code or with the reason for a failure.
    async fn complete(&self, attempt: &Attempt, code: Result<Secret, String>) {
        // A code works only once.
        self.attempt.replace(None);
        let session = self.session.get();
        let result = match code {
            Ok(code) => {
                self.set_step(Step::Code);
                account::finish(&self.api, attempt, &code).await
            }
            Err(reason) => Err(reason),
        };
        if self.session.get() != session {
            // The user has signed out or has changed the client ID, and the new key is not for that.
            let _ = self.api.account.forget(&self.api.calls).await;
            return;
        }
        if let Err(reason) = result {
            self.set_step(Step::Failed(reason));
            return;
        }
        self.stop_browser();
        self.step.replace(Step::SignedOut);
        self.clear();
        self.say("You are signed in to Spotify".into());
        self.show_player();
        self.close(SETUP);
    }
}
