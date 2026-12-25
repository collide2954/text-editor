//! Paths of the host. It can run on another system than the window, so they are only text here.

/// Whether a character stands between the parts of this path. On Linux, a name can have a `\`.
fn separates(path: &str) -> impl Fn(char) -> bool + Copy {
    let is_unix = path.starts_with(['/', '~']) || !path.contains('\\');
    move |character| character == '/' || character == '\\' && !is_unix
}

/// The last part of a path. It is empty for the top folder.
pub fn name(path: &str) -> &str {
    path.rsplit(separates(path)).next().unwrap_or_default()
}

/// The folder around a file or a folder. The top folder is in none.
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

/// The path of a name in a folder.
pub fn join(folder: &str, name: &str) -> String {
    let separator = if folder.contains('\\') && !folder.starts_with('/') { "\\" } else { "/" };
    let separator = if folder.ends_with(separates(folder)) { "" } else { separator };
    format!("{folder}{separator}{name}")
}

/// Whether a path does not begin at the present folder.
fn is_full(path: &str) -> bool {
    path.starts_with(['/', '\\', '~']) || path.get(1..2) == Some(":")
}

/// What a user means with a path in a folder.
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
    fn a_short_path_begins_at_the_folder() {
        assert_eq!(meant(Some("/a"), "b/c"), "/a/b/c");
        assert_eq!(meant(Some(r"C:\a"), "b"), r"C:\a\b");
        for full in ["/b", "~/b", r"C:\b", r"\\server\b"] {
            assert_eq!(meant(Some("/a"), full), full);
        }
        assert_eq!(meant(None, "b"), "b");
    }
}
