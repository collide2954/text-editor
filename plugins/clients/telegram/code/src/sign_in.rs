use text_editor_interface::Calls;

use crate::messages::Question;
use crate::secrets::{self, Identity, Kept, Secrets, Session};
use crate::telegram::{Connect, Failure, Step, Telegram};

/// The number of attempts for each answer.
const TRIES: usize = 3;
const CANCELED: &str = "The sign-in was canceled";
const DAMAGED: &str = "The entry in the keyring is damaged. If text-editor is in the list \
of your devices in Telegram, end that session on another device.";

/// The user, who answers the questions of a sign-in.
#[expect(async_fn_in_trait, reason = "no caller needs to move the futures to another thread")]
pub trait Ask {
    /// Returns `None` if the user cancels the sign-in.
    async fn ask(&mut self, question: &Question) -> Option<String>;
    fn say(&mut self, line: &str);
}

/// Signs in with the answers of the user, and saves the key of the new session in the keyring. The
/// error is a message for the user.
pub async fn sign_in(
    connect: &impl Connect,
    calls: &Calls,
    user: &mut impl Ask,
) -> Result<(), String> {
    let identity = match secrets::load(calls).await? {
        Kept::Secrets(Secrets { identity, session }) => {
            if is_signed_in(connect, &identity, &session).await.map_err(explain)? {
                user.say("You are signed in already.");
                return Ok(());
            }
            user.say("The last session has ended. Its `api_id` is still in the keyring.");
            identity
        }
        Kept::Damaged => {
            user.say(DAMAGED);
            ask_for_identity(user).await?
        }
        Kept::Nothing => ask_for_identity(user).await?,
    };
    let telegram = connect.connect(&identity, None).map_err(explain)?;
    let phone = ask_for(user, &Question::Phone, phone).await?;
    telegram.ask_for_code(&phone).await.map_err(explain)?;
    user.say("Telegram sends a code to your other devices or as an SMS.");
    enter(&telegram, user).await?;
    let secrets = Secrets { identity, session: telegram.session() };
    if let Err(error) = secrets::save(calls, &secrets).await {
        // Without its key, only another device could end the session.
        let end = match telegram.sign_out().await {
            Ok(()) => "You are signed out again".into(),
            Err(failure) => format!("End the session on another device, because {failure}"),
        };
        return Err(format!("{error}. {end}."));
    }
    user.say("You are signed in.");
    Ok(())
}

async fn is_signed_in(
    connect: &impl Connect,
    identity: &Identity,
    session: &Session,
) -> Result<bool, Failure> {
    match connect.connect(identity, Some(session)) {
        Ok(telegram) => telegram.is_signed_in().await,
        Err(Failure::SignedOut) => Ok(false),
        Err(failure) => Err(failure),
    }
}

async fn ask_for_identity(user: &mut impl Ask) -> Result<Identity, String> {
    user.say("Create an `api_id` and an `api_hash` at https://my.telegram.org/apps");
    user.say("They are stored only in the keyring of this computer.");
    let api_id = |text: &str| text.parse().ok().filter(|id| *id > 0);
    let api_id = ask_for(user, &Question::ApiId, api_id).await?;
    let api_hash = |text: &str| {
        let is_hash = text.len() == 32 && text.chars().all(|c| c.is_ascii_hexdigit());
        is_hash.then(|| text.to_ascii_lowercase())
    };
    let api_hash = ask_for(user, &Question::ApiHash, api_hash).await?;
    Ok(Identity { api_id, api_hash })
}

/// Repeats a question until the answer has the correct format.
async fn ask_for<T>(
    user: &mut impl Ask,
    question: &Question,
    read: impl Fn(&str) -> Option<T>,
) -> Result<T, String> {
    for _ in 0..TRIES {
        let answer = user.ask(question).await.ok_or(CANCELED)?;
        if let Some(answer) = read(answer.trim()) {
            return Ok(answer);
        }
        user.say(match question {
            Question::ApiId => "The `api_id` is a number.",
            Question::ApiHash => "The `api_hash` has 32 characters, from 0 to 9 and from a to f.",
            Question::Phone => "Enter the number with + and the country code, such as +1 555 0100.",
            Question::Code => "The code contains only digits.",
            Question::Password { .. } => "The password is empty.",
        });
    }
    Err("You are not signed in".into())
}

/// Returns the plus sign and the digits of a phone number.
fn phone(text: &str) -> Option<String> {
    let is_filler = |c: char| c.is_whitespace() || matches!(c, '-' | '(' | ')' | '.');
    let digits: String = text.strip_prefix('+')?.chars().filter(|c| !is_filler(*c)).collect();
    let is_number = (7..=15).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit());
    is_number.then(|| format!("+{digits}"))
}

/// Requests the code, and the password if the account has one.
async fn enter(telegram: &impl Telegram, user: &mut impl Ask) -> Result<(), String> {
    let digits = |text: &str| {
        let is_code = !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
        is_code.then(|| text.to_owned())
    };
    let mut question = Question::Code;
    let mut tries = TRIES;
    while tries > 0 {
        let step = if question == Question::Code {
            let code = ask_for(user, &question, digits).await?;
            telegram.enter_code(&code).await
        } else {
            // A password can begin or end with a space.
            let password = user.ask(&question).await.ok_or(CANCELED)?;
            telegram.enter_password(password.trim_end_matches(['\r', '\n'])).await
        };
        match step.map_err(explain)? {
            Step::Done => return Ok(()),
            Step::Password { hint } => {
                question = Question::Password { hint };
                tries = TRIES;
            }
            Step::Wrong => {
                tries -= 1;
                user.say("This is not correct.");
            }
        }
    }
    Err("You are not signed in. Telegram can require a pause before the next attempt".into())
}

/// Ends the Telegram session and deletes the secrets on this computer. Without a connection, both
/// stay, because the session would continue without a key that can end it.
pub async fn sign_out(telegram: &impl Telegram, calls: &Calls) -> Result<(), Failure> {
    match telegram.sign_out().await {
        Ok(()) | Err(Failure::SignedOut) => {}
        Err(failure) => return Err(failure),
    }
    let deleted = secrets::delete(calls).await;
    deleted.map_err(|error| {
        Failure::Broken(format!(
            "The session has ended, but its entry in the keyring is not deleted. {error}"
        ))
    })
}

#[expect(clippy::needless_pass_by_value, reason = "`map_err` passes the error by value")]
fn explain(failure: Failure) -> String {
    failure.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_number_loses_what_is_only_for_the_eye() {
        assert_eq!(phone("+1 (555) 010-0199").as_deref(), Some("+15550100199"));
        for wrong in ["", "+", "5550100199", "+1 555", "+1 555 O100199", "+1234567890123456"] {
            assert_eq!(phone(wrong), None, "{wrong}");
        }
    }
}
