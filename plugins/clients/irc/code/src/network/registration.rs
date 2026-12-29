//! The start of a connection, with the capabilities of the server and the login.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use text_editor_interface::Secret;

use super::{End, Network, Phase};
use crate::line::Line;

/// The capabilities that this client uses.
const WANTED: [&str; 23] = [
    "account-notify",
    "account-tag",
    "away-notify",
    "batch",
    // Without it, a server shows a new host name as a person who leaves and comes back.
    "chghost",
    "draft/chathistory",
    "draft/pre-away",
    "draft/read-marker",
    "echo-message",
    "extended-join",
    "labeled-response",
    "message-tags",
    "multi-prefix",
    "sasl",
    "server-time",
    "setname",
    "soju.im/bouncer-networks",
    "soju.im/bouncer-networks-notify",
    "standard-replies",
    "znc.in/batch",
    "znc.in/playback",
    "znc.in/self-message",
    "znc.in/server-time-iso",
];

/// The length of a request for capabilities. The line needs some space for the command.
const LONGEST_REQUEST: usize = 400;
/// The length of a part of the login in the standard.
const SASL_CHUNK: usize = 400;

/// The number of nicks that are tried before the connection ends.
const NICKS: usize = 9;

#[derive(Debug, Default)]
pub(super) struct Caps {
    available: BTreeMap<String, String>,
    pub(super) enabled: BTreeSet<String>,
    /// The number of requests without an answer.
    waiting: usize,
    password: Option<Secret>,
    /// The number of nicks that are taken.
    taken: usize,
}

impl Caps {
    fn offer(&mut self, list: &str) {
        for item in list.split_ascii_whitespace() {
            let (name, value) = item.split_once('=').unwrap_or((item, ""));
            self.available.insert(name.into(), value.into());
        }
    }

    /// Whether the bouncer is ZNC. Other servers offer some of its capabilities, but not its old
    /// form of `server-time`.
    fn is_znc(&self) -> bool {
        self.available.contains_key("znc.in/server-time-iso")
    }
}

impl Network {
    /// Whether a capability is on.
    pub(super) fn has(&self, cap: &str) -> bool {
        self.caps.enabled.contains(cap)
    }

    pub(super) fn is_znc(&self) -> bool {
        self.caps.is_znc()
    }

    /// Starts the registration on a new connection.
    pub(crate) fn start(&mut self, password: Option<Secret>, now: i64) {
        self.phase = Phase::Registering;
        self.reset(now);
        self.caps = Caps { password, ..Caps::default() };
        self.urgent("CAP", ["LS", "302"]);
        if self.settings.login.is_none()
            && let Some(Secret(password)) = self.caps.password.take()
        {
            self.urgent("PASS", [password.as_str()]);
        }
        let nick = self.settings.nick.clone();
        let real_name = self.settings.real_name.clone().unwrap_or_else(|| nick.clone());
        self.urgent("NICK", [nick.as_str()]);
        self.urgent("USER", [nick.as_str(), "0", "*", real_name.as_str()]);
        self.nick = nick;
    }

    pub(super) fn cap(&mut self, line: &Line) {
        let list = line.last().to_owned();
        match line.param(1).to_ascii_uppercase().as_str() {
            "LS" => {
                self.caps.offer(&list);
                // A star means that the list continues in the next line.
                if line.param(2) != "*" || line.params.len() < 4 {
                    self.request_caps();
                    self.go_on();
                }
            }
            "NEW" => {
                self.caps.offer(&list);
                self.request_caps();
            }
            "ACK" => {
                self.caps.waiting = self.caps.waiting.saturating_sub(1);
                for name in list.split_ascii_whitespace() {
                    match name.strip_prefix('-') {
                        Some(name) => drop(self.caps.enabled.remove(name)),
                        None => drop(self.caps.enabled.insert(name.into())),
                    }
                }
                self.go_on();
            }
            "NAK" => {
                self.caps.waiting = self.caps.waiting.saturating_sub(1);
                // The server refuses all of a request for a single wrong one.
                let names: Vec<_> = list.split_ascii_whitespace().collect();
                if names.len() > 1 {
                    for name in names {
                        self.request(name);
                    }
                }
                self.go_on();
            }
            "DEL" => {
                for name in list.split_ascii_whitespace() {
                    self.caps.enabled.remove(name);
                    self.caps.available.remove(name);
                }
            }
            _ => {}
        }
    }

    fn request_caps(&mut self) {
        let needs_login = self.phase == Phase::Registering && self.caps.password.is_some();
        let is_wanted = |name: &&str| {
            self.caps.available.contains_key(*name)
                && !self.caps.enabled.contains(*name)
                && (*name != "sasl" || needs_login)
                && (*name != "znc.in/playback" || self.caps.is_znc())
        };
        let mut requests = vec![String::new()];
        for name in WANTED.into_iter().filter(is_wanted) {
            if requests.last().is_none_or(|last| last.len() + name.len() > LONGEST_REQUEST) {
                requests.push(String::new());
            }
            if let Some(last) = requests.last_mut() {
                if !last.is_empty() {
                    last.push(' ');
                }
                last.push_str(name);
            }
        }
        for request in requests.iter().filter(|request| !request.is_empty()) {
            self.request(request);
        }
    }

    fn request(&mut self, names: &str) {
        self.caps.waiting += 1;
        self.urgent("CAP", ["REQ", names]);
    }

    /// Continues with the login after the last capability, or ends the negotiation.
    fn go_on(&mut self) {
        if self.phase != Phase::Registering || self.caps.waiting > 0 {
            return;
        }
        if self.caps.password.is_none() {
            self.end_negotiation();
        } else if self.has("sasl") {
            let mechanisms = self.caps.available.get("sasl").cloned().unwrap_or_default();
            if mechanisms.is_empty() || mechanisms.split(',').any(|name| name == "PLAIN") {
                self.urgent("AUTHENTICATE", ["PLAIN"]);
            } else {
                self.end_with("The server does not offer a login with a password", true);
            }
        } else if let Some(Secret(password)) = self.caps.password.take() {
            // ZNC and most servers accept the login in this form.
            let login = self.settings.login.clone().unwrap_or_default();
            self.urgent("PASS", [format!("{login}:{password}").as_str()]);
            if !self.caps.is_znc() {
                self.note(
                    self.last_heard,
                    "The server does not support SASL. The login was sent as the server password.",
                );
            }
            self.end_negotiation();
        }
    }

    pub(super) fn authenticate(&mut self, line: &Line) {
        if line.param(0) != "+" {
            return;
        }
        let Some(Secret(password)) = self.caps.password.take() else { return };
        let login = self.settings.login.clone().unwrap_or_default();
        let text = STANDARD.encode(format!("\0{login}\0{password}"));
        let mut rest = text.as_str();
        while rest.len() >= SASL_CHUNK {
            let (chunk, after) = rest.split_at(SASL_CHUNK);
            self.urgent("AUTHENTICATE", [chunk]);
            rest = after;
        }
        self.urgent("AUTHENTICATE", [if rest.is_empty() { "+" } else { rest }]);
    }

    /// Selects the network of a bouncer, and ends the negotiation. A server does not complete the
    /// registration before that.
    pub(super) fn end_negotiation(&mut self) {
        if let Some(upstream) = self.upstream.as_ref().map(|upstream| upstream.id.clone()) {
            if !self.has("soju.im/bouncer-networks") {
                self.end_with("The bouncer does not offer this network anymore", true);
                return;
            }
            self.urgent("BOUNCER", ["BIND", upstream.as_str()]);
        }
        self.urgent("CAP", ["END"]);
    }

    /// Tries another nick during the registration.
    pub(super) fn nick_is_taken(&mut self) {
        if self.phase != Phase::Registering {
            return;
        }
        self.caps.taken += 1;
        let taken = self.caps.taken;
        if taken > NICKS {
            self.end_with("The nick and similar ones are taken", false);
            return;
        }
        // Some servers cut a long nick, so the later ones are short.
        self.nick = match taken {
            1..=3 => format!("{}{}", self.settings.nick, "_".repeat(taken)),
            _ => format!("{}{taken}", self.settings.nick.chars().take(7).collect::<String>()),
        };
        let nick = self.nick.clone();
        self.urgent("NICK", [nick.as_str()]);
    }

    pub(super) fn end_with(&mut self, reason: &str, is_final: bool) {
        self.end.get_or_insert_with(|| End { reason: reason.into(), is_final });
    }
}
