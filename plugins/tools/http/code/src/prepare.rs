//! The values of the variables and the files of the body, before a request.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::time::Duration;

use text_editor_interface::http::Request as Message;
use text_editor_interface::text::plain_name;
use text_editor_interface::{Answer, Call, Calls, Form, Outcome, Questions, Secret, path};

use crate::compose::{Attached, address, compose, outline, texts, title};
use crate::masks::Masks;
use crate::page::{Key, Order, Vault};
use crate::source::{Part, Prompt, Request};
use crate::variables::{Scope, is_secret};

/// The time for a request without `@timeout`.
const TIME: Duration = Duration::from_secs(60);
const SCRIPT: &str = "The plugin ignores the scripts and the output files of a request";
/// The remark after a response that refuses the hidden values.
pub const REFUSED: &str = "M-x http-forget removes the hidden values of this request";

/// The values that the user has entered, until the editor closes.
#[derive(Debug, Default)]
pub struct Values {
    secrets: RefCell<BTreeMap<Vault, Secret>>,
    /// The other values by the names of their variables, for the next prompt.
    texts: RefCell<BTreeMap<String, String>>,
}

/// A request with all of its values.
#[derive(Debug)]
pub struct Ready {
    pub key: Key,
    pub message: Message,
    pub masks: Masks,
    pub vaults: Vec<Vault>,
    pub outline: String,
    /// The method and the address, without the secrets.
    pub title: String,
    pub notes: Vec<&'static str>,
    pub time: Duration,
}

/// The name of a secret in the keyring. A secret is only for the server that the user has seen in the
/// prompt, so that another file cannot send it elsewhere.
fn entry((name, server): &Vault) -> String {
    format!("{name} for {server}")
}

impl Values {
    /// Prepares a request, and gets its missing values from the user. Returns `None` if the user cancels.
    pub async fn prepare(
        &self,
        order: Order,
        calls: &Calls,
        questions: &Questions,
    ) -> Result<Option<Ready>, String> {
        let Order { key, path: document, source, request, responses } = order;
        if let Some(problem) = &request.problem {
            return Err(problem.clone());
        }
        let mut scope = Scope::new(&source, &request, &responses);
        let mut masks = Masks::default();
        let mut vaults = Vec::new();
        let mut files = Vec::new();
        let first = scope.missing(texts(&request, &files).into_iter())?;
        let has_secret_server = Cell::new(false);
        let work = Work { values: self, request: &request, calls, questions, has_secret_server };
        if !work.enter(first, &mut scope, &mut masks, &mut vaults).await? {
            return Ok(None);
        }
        for part in &request.body {
            if let Part::File { path, .. } = part {
                let place = scope.fill(path)?;
                scope.received().iter().for_each(|secret| masks.add(secret));
                let content = read(calls, &document, &place).await;
                files.push((path.clone(), content.map_err(|reason| masks.hide(&reason))?));
            }
        }
        // A file can have variables too.
        let rest = scope.missing(texts(&request, &files).into_iter())?;
        if !work.enter(rest, &mut scope, &mut masks, &mut vaults).await? {
            return Ok(None);
        }
        let message = message(&request, &scope, &files, &mut masks)?;
        let origin = message.url.origin().ascii_serialization();
        // Such as a password with a `/` before the name of the server.
        if let Some((name, _)) = vaults.iter().find(|(_, server)| *server != origin) {
            return Err(format!(
                "The value of {name} would change the server. Write {{{{%{name}}}}} instead"
            ));
        }
        let has_secret_server = work.has_secret_server.get();
        if has_secret_server && let Some(name) = message.url.host_str() {
            // The errors about a connection can contain the name of the server.
            masks.add(name);
        }
        let title = plain_name(&title(&request, &scope));
        if request.needs_yes {
            let answer = questions.ask(format!("Send {title}?"), Form::Confirmation).await;
            if answer != Some(Answer::Confirmed(true)) {
                return Ok(None);
            }
        }
        let outline = outline(&request, &scope);
        let notes = if request.has_script { vec![SCRIPT] } else { Vec::new() };
        let time = request.timeout.unwrap_or(TIME);
        Ok(Some(Ready { key, message, masks, vaults, outline, title, notes, time }))
    }

    /// Removes the hidden values of a request, also from the keyring, and returns their names.
    pub async fn forget(
        &self,
        order: Order,
        used: &[Vault],
        calls: &Calls,
    ) -> Result<Vec<String>, String> {
        let mut vaults = used.to_vec();
        if vaults.is_empty() {
            let Order { source, request, responses, .. } = order;
            let mut scope = Scope::new(&source, &request, &responses);
            let names = scope.missing(texts(&request, &[]).into_iter())?;
            let (secrets, others): (Vec<_>, Vec<_>) =
                names.into_iter().partition(|name| is_secret(name));
            for name in others {
                let value = self.texts.borrow().get(&name).cloned();
                let value =
                    value.ok_or("Send the request first, because its server is not known")?;
                scope.enter(name, value);
            }
            if let Some(server) = server(&request, &mut scope, &secrets)? {
                vaults.extend(secrets.into_iter().map(|name| (name, server.clone())));
            }
        }
        for vault in &vaults {
            self.secrets.borrow_mut().remove(vault);
        }
        let names: Vec<_> = vaults.iter().map(entry).collect();
        for name in &names {
            let result = calls.call(Call::DeleteSecret { name: name.clone() }).await;
            result.map_err(|reason| {
                format!("Removed {} only from the memory: {reason}", names.join(" and "))
            })?;
        }
        Ok(names)
    }

    /// Removes all values from the memory.
    pub fn clear(&self) {
        self.secrets.take();
        self.texts.take();
    }
}

fn message(
    request: &Request,
    scope: &Scope<'_>,
    files: &[Attached],
    masks: &mut Masks,
) -> Result<Message, String> {
    compose(request, scope, files, masks).map_err(|reason| masks.hide(&reason))
}

/// Returns the scheme, the name and the port of the server, or `None` if a secret is a part of them.
fn server(
    request: &Request,
    scope: &mut Scope<'_>,
    secrets: &[String],
) -> Result<Option<String>, String> {
    let mut with = |value: &str| {
        for name in secrets {
            scope.enter(name.clone(), value.to_owned());
        }
        address(request, scope).map(|url| url.origin().ascii_serialization())
    };
    let (one, other) = (with("1")?, with("2")?);
    Ok((one == other).then_some(one))
}

/// Reads a file of a body, whose path starts at the folder of the document.
async fn read(calls: &Calls, document: &str, file: &str) -> Result<Vec<u8>, String> {
    let is_whole = file.starts_with(['/', '\\']) || file.as_bytes().get(1) == Some(&b':');
    let folder = path::parent(document).unwrap_or_default();
    let place = if is_whole { file.to_owned() } else { path::join(folder, file) };
    match calls.call(Call::ReadFile { path: place }).await? {
        Outcome::Content(content) => Ok(content),
        _ => Err(format!("{file} cannot be read")),
    }
}

/// The parts of the plugin that enter values.
struct Work<'a> {
    values: &'a Values,
    request: &'a Request,
    calls: &'a Calls,
    questions: &'a Questions,
    /// Whether the name of the server contains a secret.
    has_secret_server: Cell<bool>,
}

impl Work<'_> {
    /// Enters the values of some variables. Returns whether the user has not canceled.
    async fn enter(
        &self,
        names: Vec<String>,
        scope: &mut Scope<'_>,
        masks: &mut Masks,
        vaults: &mut Vec<Vault>,
    ) -> Result<bool, String> {
        let (secrets, others): (Vec<_>, Vec<_>) =
            names.into_iter().partition(|name| is_secret(name));
        for name in others {
            let initial = self.values.texts.borrow().get(&name).cloned().unwrap_or_default();
            let label = format!("{}: ", self.describe(&name));
            let answer = self.questions.ask(label, Form::Text { initial }).await;
            let Some(Answer::Text(value)) = answer else { return Ok(false) };
            self.values.texts.borrow_mut().insert(name.clone(), value.clone());
            scope.enter(name, value);
        }
        if secrets.is_empty() {
            return Ok(true);
        }
        // The user sees which server gets the secret.
        let server = server(self.request, scope, &secrets)?;
        if server.is_none() {
            self.has_secret_server.set(true);
        }
        for name in secrets {
            let vault = server.clone().map(|server| (name.clone(), server));
            let Some(Secret(value)) = self.secret(&name, vault.as_ref()).await? else {
                return Ok(false);
            };
            masks.add(&value);
            vaults.extend(vault);
            scope.enter(name, value);
        }
        Ok(true)
    }

    fn describe(&self, name: &str) -> String {
        let prompt = self.request.prompts.iter().find(|prompt| prompt.name == name);
        let text = match prompt {
            Some(Prompt { description, .. }) if !description.is_empty() => description,
            _ => name,
        };
        plain_name(text)
    }

    /// Returns a secret from the memory, from the keyring or from the user.
    async fn secret(&self, name: &str, vault: Option<&Vault>) -> Result<Option<Secret>, String> {
        let mut has_keyring = false;
        if let Some(vault) = vault {
            let known = self.values.secrets.borrow().get(vault).cloned();
            if known.is_some() {
                return Ok(known);
            }
            let stored = self.calls.call(Call::LoadSecret { name: entry(vault) }).await;
            has_keyring = stored.is_ok();
            if let Ok(Outcome::Secret(Some(stored))) = stored
                && let Ok(stored) = String::from_utf8(stored)
            {
                let stored = Secret(stored);
                self.values.secrets.borrow_mut().insert(vault.clone(), stored.clone());
                return Ok(Some(stored));
            }
        }
        let server = vault.map_or_default(|(_, server)| format!(" for {server}"));
        let label = format!("{}{server}: ", self.describe(name));
        let answer = self.questions.ask(label, Form::Hidden).await;
        let Some(Answer::Hidden(value)) = answer else { return Ok(None) };
        if value.is_empty() {
            return Err(format!("The value of {name} is empty"));
        }
        let secret = Secret(value);
        let Some(vault) = vault else { return Ok(Some(secret)) };
        self.values.secrets.borrow_mut().insert(vault.clone(), secret.clone());
        if has_keyring {
            let label = format!("Keep {} in the keyring?", entry(vault));
            match self.questions.ask(label, Form::Confirmation).await {
                Some(Answer::Confirmed(true)) => {
                    let value = secret.0.clone().into_bytes();
                    self.calls.call(Call::SaveSecret { name: entry(vault), value }).await?;
                }
                Some(_) => {}
                None => return Ok(None),
            }
        }
        Ok(Some(secret))
    }
}
