//! The paths of the computer that runs the editor. `std::path` of a WebAssembly component does not know
//! the separators of Windows.

/// Whether a path has the form of Windows, such as `C:\a` or `\\server\share`.
fn is_windows(path: &str) -> bool {
    path.starts_with("\\\\") || path.as_bytes().get(1) == Some(&b':')
}

/// Returns the folder that contains a file or folder, or `None` at the top of a disk.
pub fn parent(path: &str) -> Option<&str> {
    let separators: &[char] = if is_windows(path) { &['\\', '/'] } else { &['/'] };
    let end = path.rfind(separators)?;
    let is_top = end == 0 || path[..end].ends_with(':');
    // The top of a disk keeps its separator.
    let folder = &path[..if is_top { end + 1 } else { end }];
    (folder.len() < path.len()).then_some(folder)
}

/// Returns the path of a file or folder in a folder.
pub fn join(folder: &str, name: &str) -> String {
    let separator = if is_windows(folder) { '\\' } else { '/' };
    let folder = folder.strip_suffix(['/', separator]).unwrap_or(folder);
    format!("{folder}{separator}{name}")
}

/// Returns the last part of a path.
pub fn name(path: &str) -> &str {
    match parent(path) {
        Some(folder) => path[folder.len()..].trim_start_matches(['/', '\\']),
        None => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_of_linux_has_one_separator() {
        assert_eq!(parent("/a/b\\c"), Some("/a"));
        assert_eq!(parent("/a"), Some("/"));
        assert_eq!(parent("/"), None);
        assert_eq!(parent("a"), None);
        assert_eq!(join("/a", "b"), "/a/b");
        assert_eq!(join("/", "b"), "/b");
        assert_eq!(name("/a/b"), "b");
        assert_eq!(name("/"), "/");
    }

    #[test]
    fn a_path_of_windows_has_two_separators() {
        assert_eq!(parent(r"C:\a\b"), Some(r"C:\a"));
        assert_eq!(parent(r"C:\a/b"), Some(r"C:\a"));
        assert_eq!(parent(r"C:\a"), Some(r"C:\"));
        assert_eq!(parent(r"C:\"), None);
        assert_eq!(parent(r"\\server\share\a"), Some(r"\\server\share"));
        assert_eq!(join(r"C:\", "b"), r"C:\b");
        assert_eq!(join(r"C:\a", "b"), r"C:\a\b");
        assert_eq!(name(r"C:\a\b"), "b");
    }
}
