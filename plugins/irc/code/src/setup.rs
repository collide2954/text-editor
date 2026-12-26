//! The questions about a network.

use text_editor_interface::{Answer, Form, Secret};

use crate::settings::{Settings, is_nick, read_server};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Name,
    Server,
    Tls,
    Nick,
    Login,
    Password,
}

/// The setup of a network, from the first question to the settings.
#[derive(Debug)]
pub struct Setup {
    step: Step,
    settings: Settings,
    old: Option<Settings>,
    names: Vec<String>,
    /// The last answer if it was wrong, and the reason. A wrong password is not stored.
    wrong: Option<(String, &'static str)>,
}

impl Setup {
    /// Starts the setup of a new network, or that of a known one. `names` are the other networks.
    pub fn new(old: Option<Settings>, names: Vec<String>) -> Self {
        let settings = old.clone().unwrap_or_else(|| Settings::new("", "", ""));
        Self { step: Step::Name, settings, old, names, wrong: None }
    }

    /// Returns the label of the next question and its form. After a wrong answer, the question is the
    /// same one with the reason.
    pub fn question(&self) -> (String, Form) {
        let settings = &self.settings;
        let (label, initial) = match self.step {
            Step::Name => ("Name of the network: ", settings.name.clone()),
            Step::Server => {
                let host = &settings.host;
                let initial = match settings.port {
                    Some(port) if host.contains(':') => format!("[{host}]:{port}"),
                    Some(port) => format!("{host}:{port}"),
                    None => host.clone(),
                };
                ("Server, as host or host:port: ", initial)
            }
            Step::Tls => ("Encrypt the connection with TLS?", String::new()),
            Step::Nick => ("Nick: ", settings.nick.clone()),
            Step::Login => {
                let initial = settings.login.clone().unwrap_or_default();
                ("Login (empty without an account): ", initial)
            }
            Step::Password => (self.password_label(), String::new()),
        };
        let (label, initial) = match &self.wrong {
            Some((answer, reason)) => (format!("{reason}. {label}"), answer.clone()),
            None => (label.into(), initial),
        };
        let form = match self.step {
            Step::Tls => Form::Confirmation,
            Step::Password => Form::Hidden,
            _ => Form::Text { initial },
        };
        (label, form)
    }

    fn password_label(&self) -> &'static str {
        match (&self.settings.login, self.has_old_password()) {
            (Some(_), true) => "Password (empty keeps the old one): ",
            (Some(_), false) => "Password: ",
            (None, true) => "Password of the server (empty keeps the old one): ",
            (None, false) => "Password of the server (empty without one): ",
        }
    }

    /// Whether the keyring has a password for this server and this login.
    fn has_old_password(&self) -> bool {
        let old = self.old.as_ref();
        old.is_some_and(|old| old.has_password && old.account() == self.settings.account())
    }

    /// Handles an answer. After the last one, it returns the settings and a new password. Otherwise,
    /// [`Setup::question`] has the next question.
    pub fn answer(&mut self, answer: Answer) -> Option<(Settings, Option<Secret>)> {
        let result = match (self.step, answer) {
            (Step::Tls, Answer::Confirmed(is_yes)) => {
                self.settings.tls = is_yes;
                Ok(Step::Nick)
            }
            (Step::Password, Answer::Hidden(password)) => match self.finish(password) {
                Ok(password) => return Some((self.settings.clone(), password)),
                Err(reason) => Err((String::new(), reason)),
            },
            (step, Answer::Text(text)) => {
                self.next(step, text.trim()).map_err(|reason| (text, reason))
            }
            (step, _) => Ok(step),
        };
        match result {
            Ok(step) => (self.step, self.wrong) = (step, None),
            Err(wrong) => self.wrong = Some(wrong),
        }
        None
    }

    fn next(&mut self, step: Step, word: &str) -> Result<Step, &'static str> {
        let settings = &mut self.settings;
        Ok(match step {
            Step::Name => {
                if word.is_empty() || word.contains(char::is_control) {
                    return Err("The name cannot be empty");
                }
                if self.names.iter().any(|name| name == word) {
                    return Err("Another network has this name");
                }
                settings.name = word.into();
                Step::Server
            }
            Step::Server => {
                let (host, port) = read_server(word).ok_or("This is not a server")?;
                if host != settings.host {
                    // The certificate was that of another server.
                    settings.certificate = None;
                }
                (settings.host, settings.port) = (host, port);
                Step::Tls
            }
            Step::Nick => {
                if !is_nick(word) {
                    return Err("A nick starts with a letter and cannot contain spaces");
                }
                settings.nick = word.into();
                Step::Login
            }
            Step::Login => {
                if word.contains(char::is_whitespace) || word.contains(char::is_control) {
                    return Err("A login cannot contain spaces");
                }
                settings.login = Some(word.to_owned()).filter(|login| !login.is_empty());
                Step::Password
            }
            Step::Tls | Step::Password => step,
        })
    }

    /// Returns the new password, which can start or end with a space.
    fn finish(&mut self, password: String) -> Result<Option<Secret>, &'static str> {
        if password.contains(['\0', '\r', '\n']) {
            return Err("The password has a character that the protocol cannot send");
        }
        let has_old = self.has_old_password();
        if password.is_empty() && !has_old && self.settings.login.is_some() {
            return Err("A login needs a password");
        }
        self.settings.has_password = !password.is_empty() || has_old;
        Ok((!password.is_empty()).then_some(Secret(password)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Answer {
        Answer::Text(text.into())
    }

    #[test]
    fn a_network_has_six_questions() {
        let mut setup = Setup::new(None, vec!["Other".into()]);
        let mut answer = |answer: Answer| {
            assert_eq!(setup.answer(answer), None);
            setup.question()
        };
        let form = |initial: &str| Form::Text { initial: initial.into() };
        assert_eq!(answer(text("Other")).0, "Another network has this name. Name of the network: ");
        assert_eq!(answer(text("")).0, "The name cannot be empty. Name of the network: ");
        assert_eq!(answer(text(" Example ")), ("Server, as host or host:port: ".into(), form("")));
        let wrong = "This is not a server. Server, as host or host:port: ";
        assert_eq!(answer(text("a b")), (wrong.into(), form("a b")));
        assert_eq!(answer(text("irc.example.org:7000")).1, Form::Confirmation);
        assert_eq!(answer(Answer::Confirmed(true)), ("Nick: ".into(), form("")));
        assert_eq!(answer(text("#ada")).1, form("#ada"));
        answer(text("ada"));
        assert_eq!(answer(text("ada/example")), ("Password: ".into(), Form::Hidden));
        let needed = "A login needs a password. Password: ";
        assert_eq!(answer(Answer::Hidden(String::new())), (needed.into(), Form::Hidden));
        let settings = Settings {
            port: Some(7000),
            login: Some("ada/example".into()),
            has_password: true,
            ..Settings::new("Example", "irc.example.org", "ada")
        };
        let end = setup.answer(Answer::Hidden(" cat ".into()));
        assert_eq!(end, Some((settings, Some(Secret(" cat ".into())))));
    }

    #[test]
    fn an_empty_answer_keeps_the_old_password_only_for_the_same_server() {
        let old = Settings {
            has_password: true,
            channels: vec!["#rust".into()],
            ..Settings::new("Example", "irc.example.org", "ada")
        };
        let answered = |server: &str| {
            let mut setup = Setup::new(Some(old.clone()), Vec::new());
            assert_eq!(setup.question().1, Form::Text { initial: "Example".into() });
            for answer in
                [text("Example"), text(server), Answer::Confirmed(true), text("ada"), text("")]
            {
                assert_eq!(setup.answer(answer), None);
            }
            setup.answer(Answer::Hidden(String::new())).unwrap()
        };
        assert_eq!(answered("irc.example.org"), (old.clone(), None));
        assert!(!answered("irc.example.net").0.has_password);
    }
}
