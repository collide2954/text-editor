//! The secrets of a request, which no text for the user contains.

use std::fmt::Write as _;

use text_editor_interface::Secret;

use crate::variables::encode;

/// The text in place of a secret.
pub const MASK: &str = "***";

/// The secrets of a request in the forms in which a server can repeat them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Masks(Vec<Secret>);

impl Masks {
    pub fn add(&mut self, secret: &str) {
        let quoted = serde_json::to_string(secret).unwrap_or_default();
        let quoted = quoted.strip_prefix('"').and_then(|text| text.strip_suffix('"'));
        let quoted = quoted.unwrap_or(secret);
        let encoded = encode(secret);
        let form = encoded.replace("%20", "+");
        // Some servers escape more characters in JSON than necessary.
        let slashes = quoted.replace('/', "\\/");
        let [small, large] = [false, true].map(|is_large| escape(secret, is_large));
        for text in [secret, quoted, &encoded, &form, &slashes, &small, &large] {
            if !text.is_empty() && self.0.iter().all(|own| own.0 != text) {
                self.0.push(Secret(text.to_owned()));
            }
        }
        // A secret can contain another one.
        self.0.sort_by_key(|own| std::cmp::Reverse(own.0.len()));
    }

    /// Returns a text without the secrets.
    pub fn hide(&self, text: &str) -> String {
        let hide = |text: String, own: &Secret| {
            if text.contains(&own.0) { text.replace(&own.0, MASK) } else { text }
        };
        self.0.iter().fold(text.to_owned(), hide)
    }
}

/// Returns a string for JSON in which each special character has a number, such as `\u002b` for `+`.
fn escape(text: &str, is_large: bool) -> String {
    let mut escaped = String::new();
    for letter in text.chars() {
        match letter {
            '\\' => escaped.push_str(r"\\"),
            '+' | '&' | '<' | '>' | '\'' | '"' | '`' => {
                let number = u32::from(letter);
                let _ = if is_large {
                    write!(escaped, "\\u{number:04X}")
                } else {
                    write!(escaped, "\\u{number:04x}")
                };
            }
            _ => escaped.push(letter),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_hidden_in_each_form() {
        let mut masks = Masks::default();
        masks.add("a \"b\"&");
        masks.add("a \"b\"&c");
        masks.add("");
        let text = r#"a "b"&c, a "b"&, a \"b\"&c, a%20%22b%22%26, a+%22b%22%26c, a b"#;
        assert_eq!(masks.hide(text), "***, ***, ***, ***, ***, a b");
        assert!(!format!("{masks:?}").contains('b'));
        assert_eq!(Masks::default().hide("a"), "a");
    }

    #[test]
    fn a_secret_is_hidden_in_the_json_of_other_servers() {
        let mut masks = Masks::default();
        masks.add("aB+/c=");
        let text = r#"["aB+\/c=", "aB\u002B/c=", "aB\u002b/c=", "aB+/c="]"#;
        assert_eq!(masks.hide(text), r#"["***", "***", "***", "***"]"#);
    }
}
