//! Paths on the host, which can run on a different operating system than the window. The paths are
//! strings, because `std::path::Path` supports only the syntax of its own system.

use std::env;
use std::sync::LazyLock;

/// Returns a predicate for the separators in this path. On Linux, a name can contain a `\`.
fn separates(path: &str) -> impl Fn(char) -> bool + Copy {
    let is_unix = path.starts_with(['/', '~']) || !path.contains('\\');
    move |character| character == '/' || character == '\\' && !is_unix
}

/// Returns the last component of a path, which is empty for the root folder.
pub fn name(path: &str) -> &str {
    path.rsplit(separates(path)).next().unwrap_or_default()
}

/// Returns the extension of a file name. A name that starts with its only period does not have one.
pub fn extension(name: &str) -> Option<&str> {
    let (stem, extension) = name.rsplit_once('.')?;
    (!stem.is_empty()).then_some(extension)
}

/// Returns the parent folder of a path, or `None` for the root folder.
pub fn folder(path: &str) -> Option<&str> {
    let at = path.rfind(separates(path))?;
    let (folder, rest) = path.split_at(at);
    let is_top = folder.is_empty() || folder.ends_with(':');
    match (is_top, rest.len() > 1) {
        (true, false) => None,
        (true, true) => Some(&path[..=at]),
        (false, _) => Some(folder),
    }
}

/// Returns a path with `~` in place of the home folder of the user.
pub fn from_home(path: &str) -> String {
    static HOME: LazyLock<Option<String>> =
        LazyLock::new(|| Some(env::home_dir()?.to_str()?.to_owned()));
    match HOME.as_deref().and_then(|home| inside(home, path)) {
        Some("") => "~".into(),
        Some(rest) => format!("~{}{rest}", separator(path)),
        None => path.to_owned(),
    }
}

/// Returns the separator that the paths in a folder have.
pub fn separator(folder: &str) -> &'static str {
    if folder.contains('\\') && !folder.starts_with('/') { "\\" } else { "/" }
}

/// Returns the path of a name in a folder.
pub fn join(folder: &str, name: &str) -> String {
    let separator = if folder.ends_with(separates(folder)) { "" } else { separator(folder) };
    format!("{folder}{separator}{name}")
}

/// Returns the path relative to a folder that contains it, or `None` if the folder does not. The
/// result is empty for the folder itself.
pub fn inside<'a>(folder: &str, path: &'a str) -> Option<&'a str> {
    let rest = path.strip_prefix(folder)?;
    let is_part = rest.is_empty() || folder.ends_with(separates(folder));
    if is_part { Some(rest) } else { rest.strip_prefix(separates(path)) }
}

/// Returns the new path of a file after a move of `from` to `to`, where `from` is the file or a
/// folder that contains it. Returns `None` for any other file.
pub fn moved(path: &str, from: &str, to: &str) -> Option<String> {
    let rest = inside(from, path)?;
    Some(if rest.is_empty() { to.to_owned() } else { join(to, rest) })
}

/// Returns the last full path in the input of a prompt that starts with a folder. As in Emacs, a
/// `~` or a second absolute path replaces the path before it.
pub fn last_full(typed: &str) -> &str {
    let separates = separates(typed);
    let starts_again = |rest: &str| {
        let has_drive = rest.get(1..2) == Some(":") && typed.get(1..2) == Some(":");
        let after_home = rest.strip_prefix('~');
        rest.starts_with(separates)
            || after_home.is_some_and(|rest| rest.is_empty() || rest.starts_with(separates))
            || has_drive
    };
    let mut starts = typed.match_indices(separates).filter(|(at, _)| *at > 0);
    let start = starts.rfind(|(at, _)| starts_again(&typed[at + 1..]));
    start.map_or(typed, |(at, _)| &typed[at + 1..])
}

/// Returns the path that the input of a prompt means if the input started with a folder.
pub fn from_prompt(folder: Option<&str>, typed: &str) -> String {
    let path = meant(folder, last_full(typed));
    // Only on Linux is `//b` a second absolute path after the root folder. On Windows, it is the
    // name of a server.
    let is_linux = folder.is_some_and(|folder| folder.starts_with('/'));
    match path.strip_prefix('/') {
        Some(rest) if is_linux && rest.starts_with('/') => rest.to_owned(),
        _ => path,
    }
}

/// Whether a path is absolute or starts at the home folder.
fn is_full(path: &str) -> bool {
    path.starts_with(['/', '\\', '~']) || path.get(1..2) == Some(":")
}

/// Resolves a typed path, which can be relative to a folder.
pub fn meant(folder: Option<&str>, typed: &str) -> String {
    match folder {
        Some(folder) if !is_full(typed) => join(folder, typed),
        _ => typed.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_has_a_name_in_a_folder() {
        for (path, around, own) in [
            ("/a/b.rs", Some("/a"), "b.rs"),
            ("/a", Some("/"), "a"),
            ("/", None, ""),
            ("/a/b\\c", Some("/a"), "b\\c"),
            (r"C:\a\b.rs", Some(r"C:\a"), "b.rs"),
            (r"C:\a", Some(r"C:\"), "a"),
            (r"C:\", None, ""),
        ] {
            assert_eq!((folder(path), name(path)), (around, own), "{path}");
            if let Some(around) = around {
                assert_eq!(join(around, own), path);
            }
        }
    }

    #[test]
    fn a_path_in_the_home_folder_is_short() {
        let home = env::home_dir().unwrap();
        let home = home.to_str().unwrap();
        assert_eq!(from_home(home), "~");
        let separator = separator(home);
        assert_eq!(from_home(&join(home, "a")), format!("~{separator}a"));
        assert_eq!(from_home("/elsewhere/a"), "/elsewhere/a");
        assert_eq!(from_home(&format!("{home}-other")), format!("{home}-other"));
    }

    #[test]
    fn a_path_moves_with_its_folder() {
        assert_eq!(moved("/a/b", "/a/b", "/c"), Some("/c".into()));
        assert_eq!(moved("/a/b/c", "/a", "/x/y"), Some("/x/y/b/c".into()));
        assert_eq!(moved(r"C:\a\b", r"C:\a", r"C:\x"), Some(r"C:\x\b".into()));
        assert_eq!(moved("/ab", "/a", "/x"), None);
        assert_eq!(inside("/", "/a"), Some("a"));
    }

    #[test]
    fn a_second_full_path_replaces_the_first() {
        for (typed, meant) in [
            ("/a/b", "/a/b"),
            ("/a//b/c", "/b/c"),
            ("/a/~/b", "~/b"),
            ("/a//b/~/c", "~/c"),
            ("/a/~b", "/a/~b"),
            ("//a", "//a"),
            ("a", "a"),
            ("", ""),
            (r"C:\a\D:\b", r"D:\b"),
            (r"\\server\b", r"\\server\b"),
        ] {
            assert_eq!(last_full(typed), meant, "{typed}");
        }
    }

    #[test]
    fn the_input_of_a_prompt_means_a_path() {
        assert_eq!(from_prompt(Some("/"), "//b"), "/b");
        assert_eq!(from_prompt(Some("/a"), "/a//b"), "/b");
        assert_eq!(from_prompt(Some("/a"), "b"), "/a/b");
        assert_eq!(from_prompt(Some(r"C:\a"), "//server/b"), "//server/b");
        assert_eq!(from_prompt(None, "b"), "b");
    }

    #[test]
    fn a_short_path_begins_at_the_folder() {
        assert_eq!(meant(Some("/a"), "b/c"), "/a/b/c");
        assert_eq!(meant(Some(r"C:\a"), "b"), r"C:\a\b");
        for full in ["/b", "~/b", r"C:\b", r"\\server\b"] {
            assert_eq!(meant(Some("/a"), full), full);
        }
        assert_eq!(meant(None, "b"), "b");
    }
}
