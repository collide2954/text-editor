use std::io;
use std::sync::Arc;

use tokio::task::spawn_blocking;

use crate::secrets::{Identity, Secrets, Session};
use crate::telegram::{Connect, Failure, Step, Telegram};
use crate::vault::{Kept, Vault};

/// How often the user can write a wrong code or password.
const TRIES: usize = 3;
pub(crate) const DAMAGED: &str = "The entry in the store is damaged. If text-editor is in the list \
of your devices in Telegram, end that session on another device.";

/// What the program needs from the user for a sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    ApiId,
    ApiHash,
    Phone,
    Code,
    Password { hint: Option<String> },
}

impl Question {
    pub fn text(&self) -> String {
        match self {
            Self::ApiId => "api_id: ".into(),
            Self::ApiHash => "api_hash (it stays hidden): ".into(),
            Self::Phone => "Phone number, with + and the country: ".into(),
            Self::Code => "Code from Telegram: ".into(),
            Self::Password { hint: Some(hint) } if !hint.is_empty() => {
                format!("Password (it stays hidden, your hint is \"{hint}\"): ")
            }
            Self::Password { .. } => "Password (it stays hidden): ".into(),
        }
    }

    /// Whether the letters of the answer stay off the screen.
    pub const fn is_hidden(&self) -> bool {
        matches!(self, Self::ApiHash | Self::Password { .. })
    }
}

/// The user in front of a terminal.
#[expect(async_fn_in_trait, reason = "no caller needs to move the futures to another thread")]
pub trait Ask {
    async fn ask(&mut self, question: &Question) -> io::Result<String>;
    fn say(&mut self, line: &str);
}

/// Works with the store on a thread for it, because the store can wait for the user.
pub(crate) async fn with<V: Vault, T: Send + 'static>(
    vault: &Arc<V>,
    work: impl FnOnce(&V) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let vault = Arc::clone(vault);
    let result = spawn_blocking(move || work(&vault)).await;
    result.unwrap_or_else(|_| Err("The store for secrets of the system does not work".into()))
}

/// Asks the user for all that a sign-in needs, and puts the key of the new session into the store.
/// An error is a sentence for the user.
pub async fn sign_in(
    connect: &impl Connect,
    vault: &Arc<impl Vault>,
    user: &mut impl Ask,
) -> Result<(), String> {
    let identity = match with(vault, Vault::load).await? {
        Kept::Secrets(Secrets { identity, session }) => {
            if is_signed_in(connect, &identity, &session).await.map_err(explain)? {
                user.say("You are signed in already.");
                return Ok(());
            }
            user.say("The last session has ended. Its api_id is still in the store.");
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
    user.say("Telegram sends a code to your other devices, or as an SMS.");
    enter(&telegram, user).await?;
    let secrets = Secrets { identity, session: telegram.session() };
    if let Err(error) = with(vault, move |vault| vault.save(&secrets)).await {
        // Nobody could end a session whose key is lost.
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
    user.say("Telegram gives you an api_id and an api_hash at https://my.telegram.org/apps");
    user.say("They stay in the store for secrets of this computer.");
    let api_id = |text: &str| text.parse().ok().filter(|id| *id > 0);
    let api_id = ask_for(user, &Question::ApiId, api_id).await?;
    let api_hash = |text: &str| {
        let is_hash = text.len() == 32 && text.chars().all(|c| c.is_ascii_hexdigit());
        is_hash.then(|| text.to_ascii_lowercase())
    };
    let api_hash = ask_for(user, &Question::ApiHash, api_hash).await?;
    Ok(Identity { api_id, api_hash })
}

/// Asks until the answer has the right form.
async fn ask_for<T>(
    user: &mut impl Ask,
    question: &Question,
    read: impl Fn(&str) -> Option<T>,
) -> Result<T, String> {
    for _ in 0..TRIES {
        let answer = user.ask(question).await.map_err(|error| error.to_string())?;
        if let Some(answer) = read(answer.trim()) {
            return Ok(answer);
        }
        user.say(match question {
            Question::ApiId => "The api_id is a number.",
            Question::ApiHash => "The api_hash has 32 characters, from 0 to 9 and from a to f.",
            Question::Phone => "Write the number with + and the country, such as +1 555 0100.",
            Question::Code => "The code has digits only.",
            Question::Password { .. } => "The password is empty.",
        });
    }
    Err("You are not signed in".into())
}

/// The digits of a phone number, with a plus before them.
fn phone(text: &str) -> Option<String> {
    let is_filler = |c: char| c.is_whitespace() || matches!(c, '-' | '(' | ')' | '.');
    let digits: String = text.strip_prefix('+')?.chars().filter(|c| !is_filler(*c)).collect();
    let is_number = (7..=15).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit());
    is_number.then(|| format!("+{digits}"))
}

/// Takes the code, and the password if there is one.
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
            let password = user.ask(&question).await.map_err(|error| error.to_string())?;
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
                user.say("Telegram says that this is wrong.");
            }
        }
    }
    Err("You are not signed in. Telegram can want a pause before the next try".into())
}

/// Ends the session at Telegram and deletes the secrets of this computer. Without a connection, both
/// stay, because the session would go on without a key to end it.
pub async fn sign_out(telegram: &impl Telegram, vault: &Arc<impl Vault>) -> Result<(), Failure> {
    match telegram.sign_out().await {
        Ok(()) | Err(Failure::SignedOut) => {}
        Err(failure) => return Err(failure),
    }
    let deleted = with(vault, Vault::delete).await;
    deleted.map_err(|error| {
        Failure::Broken(format!(
            "The session has ended, but its entry in the store is there. {error}"
        ))
    })
}

#[expect(clippy::needless_pass_by_value, reason = "it follows map_err")]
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

    #[test]
    fn a_hint_for_the_password_shows_only_when_there_is_one() {
        let text = |hint: Option<&str>| Question::Password { hint: hint.map(str::to_owned) }.text();
        assert_eq!(text(None), text(Some("")));
        assert!(text(Some("cat")).contains("\"cat\""));
    }
}
