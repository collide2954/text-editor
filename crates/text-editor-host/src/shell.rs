//! Quoting of commands for the shell.

use std::path::Path;

/// Returns the command line that runs a program in a folder. The error is the word that cannot be
/// quoted. `folder` is `None` if the shell is already in the folder.
pub fn line(folder: Option<&Path>, words: &[String]) -> Result<String, String> {
    let quote = if cfg!(windows) { for_windows } else { for_unix };
    let quoted = |word: &str| {
        let is_plain = !word.chars().any(char::is_control);
        is_plain.then(|| quote(word)).flatten().ok_or_else(|| word.to_owned())
    };
    let words = words.iter().map(|word| quoted(word)).collect::<Result<Vec<_>, _>>()?.join(" ");
    let Some(folder) = folder else { return Ok(words) };
    let folder = quoted(folder.to_str().ok_or_else(|| folder.display().to_string())?)?;
    let go = if cfg!(windows) { "cd /d" } else { "cd" };
    Ok(format!("{go} {folder} && {words}"))
}

/// Quotes a word for every shell that supports single quotes. A backslash is placed outside the
/// quotes, because shells interpret it differently inside them.
#[expect(clippy::unnecessary_wraps, reason = "same signature as `for_windows`, which can fail")]
fn for_unix(word: &str) -> Option<String> {
    if is_simple(word, "-_./:@+,") {
        return Some(word.to_owned());
    }
    let inner = word.chars().fold(String::new(), |mut text, c| {
        match c {
            '\\' => text.push_str(r"'\\'"),
            '\'' => text.push_str(r"'\''"),
            _ => text.push(c),
        }
        text
    });
    Some(format!("'{inner}'"))
}

/// Quotes a word for `cmd`, which expands variables even inside quotes. Returns `None` for a word
/// with `"` or `%`, and for a word that needs quotes and ends with a backslash.
fn for_windows(word: &str) -> Option<String> {
    if is_simple(word, r"-_./:@+\") {
        return Some(word.to_owned());
    }
    let is_safe = !word.contains(['"', '%']) && !word.ends_with('\\');
    is_safe.then(|| format!("\"{word}\""))
}

fn is_simple(word: &str, signs: &str) -> bool {
    !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || signs.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_stays_one_word_in_a_shell() {
        for (word, unix, windows) in [
            ("test", "test", Some("test")),
            ("-v", "-v", Some("-v")),
            ("", "''", Some("\"\"")),
            ("^TestA$", "'^TestA$'", Some("\"^TestA$\"")),
            ("a b;c&d", "'a b;c&d'", Some("\"a b;c&d\"")),
            ("é", "'é'", Some("\"é\"")),
            ("=a", "'=a'", Some("\"=a\"")),
            ("%PATH%", "'%PATH%'", None),
            ("a\"b", "'a\"b'", None),
            ("it's", r"'it'\''s'", Some("\"it's\"")),
            (r"a\", r"'a'\\''", Some(r"a\")),
            (r"a b\", r"'a b'\\''", None),
        ] {
            assert_eq!(for_unix(word).as_deref(), Some(unix), "{word}");
            assert_eq!(for_windows(word).as_deref(), windows, "{word}");
        }
    }

    /// The shells of this computer read each word as it was.
    #[cfg(unix)]
    #[test]
    fn the_shells_read_the_words_back() {
        let words = ["it's", r"\", r"a\\'b\'", "$HOME `ls` $(ls)", "~", "*", "!!", "é\"", ""];
        let quoted = words.map(|word| for_unix(word).unwrap()).join(" ");
        for shell in ["sh", "bash", "zsh", "fish"] {
            let line = format!("printf '%s|' {quoted}");
            let Ok(output) = std::process::Command::new(shell).args(["-c", &line]).output() else {
                continue;
            };
            let read = String::from_utf8(output.stdout).unwrap();
            assert_eq!(read, words.map(|word| format!("{word}|")).concat(), "{shell}");
        }
    }

    #[test]
    fn a_line_names_the_folder_and_refuses_keys() {
        let words = |word: &str| ["go".to_owned(), word.to_owned()];
        assert_eq!(line(None, &words("test")).unwrap(), "go test");
        let elsewhere = line(Some(Path::new("/a b")), &words("test")).unwrap();
        let quoted = if cfg!(windows) { "cd /d \"/a b\"" } else { "cd '/a b'" };
        assert_eq!(elsewhere, format!("{quoted} && go test"));
        for word in ["a\rb", "\u{1b}", "\u{3}", "a\nb", "\u{85}"] {
            assert_eq!(line(None, &words(word)).unwrap_err(), word);
        }
        assert_eq!(line(Some(Path::new("/a\n")), &words("test")).unwrap_err(), "/a\n");
    }
}
