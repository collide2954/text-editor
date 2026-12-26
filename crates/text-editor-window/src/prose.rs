//! The files that are prose, for those without a plugin for their language.

use crate::path;

const EXTENSIONS: &[&str] =
    &["adoc", "asciidoc", "markdown", "md", "org", "rst", "tex", "text", "txt"];

/// The names without an extension that many projects have, and those of the messages for which Git opens
/// an editor.
const NAMES: &[&str] = &[
    "AUTHORS",
    "CHANGELOG",
    "CONTRIBUTING",
    "COPYING",
    "INSTALL",
    "LICENSE",
    "NEWS",
    "NOTICE",
    "README",
    "TODO",
    "COMMIT_EDITMSG",
    "MERGE_MSG",
    "TAG_EDITMSG",
];

/// Whether a file with this name contains prose.
pub fn is_prose(name: &str) -> bool {
    let is_in = |all: &[&str], own: &str| all.iter().any(|name| name.eq_ignore_ascii_case(own));
    match path::extension(name) {
        Some(extension) => is_in(EXTENSIONS, extension),
        None => is_in(NAMES, name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_tells_whether_a_file_is_prose() {
        for name in ["notes.md", "NOTES.TXT", "a.b.rst", "README", "readme", "COMMIT_EDITMSG"] {
            assert!(is_prose(name), "{name}");
        }
        for name in ["main.rs", "Makefile", "md", ".txt", "notes.md.rs", "a.csv", "paper.qmd", ""] {
            assert!(!is_prose(name), "{name}");
        }
    }
}
