//! The view with the steps of the sign-in.

use text_editor_interface::text::{length, wrap};
use text_editor_interface::{Line, Piece, Tone, View};

use super::{INDENT, SETUP, SETUP_KEYS, head, text};
use crate::sign_in::{PORT, redirect};

/// The state of the sign-in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Step {
    #[default]
    SignedOut,
    /// The browser shows the page of Spotify.
    Browser {
        /// Whether the browser can return to the plugin by itself.
        returns: bool,
    },
    /// Spotify checks the code.
    Code,
    Failed(String),
}

#[derive(Debug)]
pub struct Setup<'a> {
    pub client: Option<&'a str>,
    pub step: &'a Step,
}

const REASON: &str = "Spotify lets a program control the player only through an app that its user has \
registered. You need Premium for this, and the app is only for you. This takes a few minutes, once.";

/// The steps before the sign-in. The third one is an address that the user copies.
const STEPS: [&str; 6] = [
    "Press o. Sign in on the page, and select Create app.",
    "Enter a name and a description, such as text-editor. Add this redirect URI:",
    "",
    "If the page has a list of APIs, select Web API. Accept the terms and save the app.",
    "Copy the client ID of the app. Press i to enter it. The client secret is not needed.",
    "Press s. The browser shows what the app can do in your account. Agree to it there.",
];

impl Setup<'_> {
    pub fn view(&self, width: usize) -> View {
        let space = width.saturating_sub(2 * INDENT + 3).max(20);
        let mut lines = head(&SETUP_KEYS, width);
        lines.extend(wrap(REASON, space).iter().map(|line| text(INDENT, line, Tone::Plain)));
        lines.push(Line::default());
        let mut number = 0;
        for step in STEPS {
            if step.is_empty() {
                lines.push(text(INDENT + 3, &redirect(PORT), Tone::Head));
                continue;
            }
            number += 1;
            for (index, line) in wrap(step, space).iter().enumerate() {
                let mut pieces = vec![Piece::new(INDENT + 3, line, Tone::Plain)];
                if index == 0 {
                    pieces.insert(0, Piece::new(INDENT, number.to_string(), Tone::Quiet));
                }
                lines.push(Line { pieces, ..Line::default() });
            }
        }
        lines.push(Line::default());
        let (state, tone) = self.state();
        let client = self.client.unwrap_or("missing");
        for (name, value, tone) in [("Client ID", client, Tone::Plain), ("Sign-in", &state, tone)] {
            let start = INDENT + length("Client ID") + 2;
            for (index, line) in wrap(value, width.saturating_sub(start).max(20)).iter().enumerate()
            {
                let mut pieces = vec![Piece::new(start, line, tone)];
                if index == 0 {
                    pieces.insert(0, Piece::new(INDENT, name, Tone::Quiet));
                }
                lines.push(Line { pieces, ..Line::default() });
            }
        }
        View {
            id: SETUP,
            name: "*spotify-setup*".into(),
            kind: "spotify-setup".into(),
            status: "not signed in".into(),
            is_unfinished: false,
            lines,
            input: None,
        }
    }

    fn state(&self) -> (String, Tone) {
        match self.step {
            Step::SignedOut if self.client.is_none() => ("Enter the client ID first with i".into(), Tone::Plain),
            Step::SignedOut => ("Press s to start it".into(), Tone::Plain),
            Step::Browser { returns: true } => (
                "Waiting for the browser. If its last page does not open, copy the address of that page, \
                 and press y"
                    .into(),
                Tone::Plain,
            ),
            Step::Browser { returns: false } => (
                "Waiting for the browser. Its last page does not open. Copy the address of that page, \
                 and press y"
                    .into(),
                Tone::Plain,
            ),
            Step::Code => ("Checking the code".into(), Tone::Plain),
            Step::Failed(reason) => (reason.clone(), Tone::Wrong),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::tests::below_keys;

    #[test]
    fn the_steps_name_the_exact_address() {
        let view = Setup { client: None, step: &Step::SignedOut }.view(100);
        let lines = below_keys(&view);
        assert!(lines.contains(&"     http://127.0.0.1:43821/callback".to_owned()), "{lines:#?}");
        assert_eq!(
            lines[lines.len() - 2..],
            ["  Client ID  missing", "  Sign-in    Enter the client ID first with i"]
        );
    }

    #[test]
    fn a_problem_of_the_sign_in_is_at_the_end() {
        let step = Step::Failed("You did not allow the access to your account".into());
        let view = Setup { client: Some("0123"), step: &step }.view(60);
        assert_eq!(view.lines.last().unwrap().pieces.last().unwrap().tone, Tone::Wrong);
        for line in below_keys(&view) {
            assert!(length(&line) <= 60, "{line}");
        }
    }
}
