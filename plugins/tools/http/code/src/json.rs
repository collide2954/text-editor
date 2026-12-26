//! JSON in the bodies of responses.

use serde::de::IgnoredAny;
use serde_json::Value;

/// The number of spaces of a level.
const INDENT: usize = 2;
/// The level after which the indentation stays the same.
const DEEPEST: usize = 32;
/// Maximum number of bytes with the indentation.
const LONGEST: usize = 32 * 1024 * 1024;

/// Returns JSON with one value on each line, or `None` if the string is not JSON. Each name and each value
/// stays as it is, also a number with many digits.
pub fn indent(text: &str) -> Option<String> {
    serde_json::from_str::<IgnoredAny>(text).ok()?;
    let mut indented = String::with_capacity(text.len() * 2);
    let mut level = 0_usize;
    let mut rest = text.char_indices().peekable();
    let new_line = |indented: &mut String, level: usize| {
        indented.push('\n');
        indented.extend(std::iter::repeat_n(' ', level.min(DEEPEST) * INDENT));
    };
    while let Some((start, letter)) = rest.next() {
        match letter {
            '"' => {
                let mut is_escaped = false;
                let end = rest.by_ref().find(|(_, letter)| {
                    let is_end = *letter == '"' && !is_escaped;
                    is_escaped = *letter == '\\' && !is_escaped;
                    is_end
                });
                indented.push_str(&text[start..end.map_or(text.len(), |(end, _)| end + 1)]);
            }
            '{' | '[' => {
                indented.push(letter);
                while rest.next_if(|(_, letter)| letter.is_ascii_whitespace()).is_some() {}
                if let Some((_, end)) = rest.next_if(|(_, letter)| matches!(letter, '}' | ']')) {
                    indented.push(end);
                } else {
                    level += 1;
                    new_line(&mut indented, level);
                }
            }
            '}' | ']' => {
                level = level.saturating_sub(1);
                new_line(&mut indented, level);
                indented.push(letter);
            }
            ',' => {
                indented.push(letter);
                new_line(&mut indented, level);
            }
            ':' => indented.push_str(": "),
            _ if letter.is_ascii_whitespace() => {}
            _ => indented.push(letter),
        }
        if indented.len() > LONGEST {
            return None;
        }
    }
    Some(indented)
}

/// Returns the value at a path such as `$.user.id`, `$.items[0]` or `$['first name']`, or `None` if
/// the JSON lacks it. A string is without its quotes.
pub fn find(body: &[u8], path: &str) -> Result<Option<String>, String> {
    let steps = steps(path).ok_or_else(|| format!("The plugin cannot read the path {path}"))?;
    let value: Value =
        serde_json::from_slice(body).map_err(|_| format!("The body for {path} is not JSON"))?;
    let found = steps.iter().try_fold(&value, |value, step| match step {
        Step::Name(name) => value.get(name),
        Step::Index(index) => value.get(index),
    });
    Ok(found.map(|value| match value {
        Value::String(text) => text.clone(),
        value => value.to_string(),
    }))
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Name(String),
    Index(usize),
}

/// Reads the simple paths of `JSONPath`, which lead to one value.
fn steps(path: &str) -> Option<Vec<Step>> {
    let mut rest = path.strip_prefix('$').unwrap_or(path);
    let mut steps = Vec::new();
    let mut is_first = rest.len() == path.len();
    while !rest.is_empty() {
        if let Some(inner) = rest.strip_prefix('[') {
            let quote = inner.chars().next().filter(|first| matches!(first, '"' | '\''));
            let (step, end) = if let Some(quote) = quote {
                let end = inner[1..].find(quote)? + 1;
                (Step::Name(inner[1..end].to_owned()), end + 1)
            } else {
                let end = inner.find(']')?;
                (Step::Index(inner[..end].trim().parse().ok()?), end)
            };
            steps.push(step);
            rest = inner[end..].strip_prefix(']')?;
        } else {
            let name = if is_first { rest } else { rest.strip_prefix('.')? };
            let end = name.find(['.', '[']).unwrap_or(name.len());
            if end == 0 || name[..end].contains(['*', '?', '(', '@']) {
                return None;
            }
            steps.push(Step::Name(name[..end].to_owned()));
            rest = &name[end..];
        }
        is_first = false;
    }
    Some(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_keeps_its_digits_and_its_escapes() {
        let text = r#" {"b":1.10,"a":[12345678901234567890123,"x\"\\",{} ,[ ]],"c":{"d":null}} "#;
        let expected = r#"{
  "b": 1.10,
  "a": [
    12345678901234567890123,
    "x\"\\",
    {},
    []
  ],
  "c": {
    "d": null
  }
}"#;
        assert_eq!(indent(text).as_deref(), Some(expected));
        assert_eq!(indent("\"a, b: {c}\"").as_deref(), Some("\"a, b: {c}\""));
        for text in ["", "<p>", "{\"a\":}", "{} {}", "a"] {
            assert_eq!(indent(text), None, "{text}");
        }
    }

    #[test]
    fn a_deep_value_has_a_limit() {
        let deep = |count: usize| "[".repeat(count) + &"]".repeat(count);
        let lines = indent(&deep(100)).map_or(0, |text| text.lines().count());
        assert_eq!(lines, 199);
        assert_eq!(indent(&deep(1_000_000)), None);
    }

    #[test]
    fn a_path_leads_to_one_value() {
        let body = br#"{"token":"abc","user":{"first name":"Ann","ids":[7,true]},"a.b":null}"#;
        for (path, value) in [
            ("$.token", Some("abc")),
            ("token", Some("abc")),
            ("$.user.ids[0]", Some("7")),
            ("$.user.ids[1]", Some("true")),
            ("$.user['first name']", Some("Ann")),
            ("$[\"a.b\"]", Some("null")),
            ("$.user.ids", Some("[7,true]")),
            ("$.user.ids[2]", None),
            ("$.token.x", None),
        ] {
            assert_eq!(find(body, path), Ok(value.map(str::to_owned)), "{path}");
        }
        for path in ["$..token", "$.*", "$[?(@.a)]", "$['a", "$[-1]", "$[0", "$.a.", "$x"] {
            assert!(find(body, path).is_err_and(|error| error.contains("path")), "{path}");
        }
        assert!(find(b"<p>", "$.a").is_err());
    }
}
