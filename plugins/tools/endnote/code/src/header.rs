//! The `.bib` files that a document names, in its header or in the files of its Quarto project.

use text_editor_interface::path;

/// The names of the files with the settings of a Quarto project. The second one is for a folder.
pub const SETTINGS: [&str; 2] = ["_quarto.yml", "_metadata.yml"];

/// Returns the files after `bibliography` in the header of a document.
pub fn of_document(text: &str) -> Vec<String> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Vec::new();
    }
    let lines: Vec<_> =
        lines.take_while(|line| !matches!(line.trim_end(), "---" | "...")).collect();
    of_settings(&lines.join("\n"))
}

/// Returns the files after `bibliography` in a YAML file. The value is a string or a list.
pub fn of_settings(text: &str) -> Vec<String> {
    let mut lines = text.lines();
    let Some(value) = lines.by_ref().find_map(|line| line.strip_prefix("bibliography:")) else {
        return Vec::new();
    };
    let value = uncommented(value).trim();
    let items: Vec<&str> = if let Some(list) = value.strip_prefix('[') {
        list.trim_end_matches(']').split(',').collect()
    } else if value.is_empty() {
        let is_part = |line: &&str| line.starts_with([' ', '-', '#']) || line.trim().is_empty();
        let lines = lines.take_while(is_part).map(|line| uncommented(line).trim());
        lines.map(|line| line.strip_prefix('-').unwrap_or(line)).collect()
    } else {
        vec![value]
    };
    let items = items.iter().map(|item| item.trim().trim_matches(['"', '\'']));
    items.filter(|item| !item.is_empty()).map(str::to_owned).collect()
}

fn uncommented(line: &str) -> &str {
    let is_comment = |at: &usize| *at == 0 || line[..*at].ends_with([' ', '\t']);
    let start = line.match_indices('#').map(|(at, _)| at).find(is_comment);
    &line[..start.unwrap_or(line.len())]
}

/// Returns the full path of a file that a document or a settings file in `folder` names. A path that
/// starts with a slash starts at the project in Quarto.
pub fn resolve(folder: &str, project: Option<&str>, file: &str) -> String {
    let is_windows = file.as_bytes().get(1) == Some(&b':') || file.starts_with("\\\\");
    if is_windows {
        return file.to_owned();
    }
    let (start, file) = match (file.strip_prefix('/'), project) {
        (Some(inner), Some(project)) => (project, inner),
        (Some(_), None) => return file.to_owned(),
        (None, _) => (folder, file),
    };
    let mut path = start.to_owned();
    for name in file.split(['/', '\\']) {
        match name {
            "" | "." => {}
            ".." => path = path::parent(&path).unwrap_or(&path).to_owned(),
            name => path = path::join(&path, name),
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_names_the_files() {
        let read =
            |value: &str| of_document(&format!("---\ntitle: A\n{value}\nformat: html\n---\nText"));
        let none = Vec::<String>::new();
        for value in [
            "bibliography: a.bib",
            "bibliography: \"a.bib\"  # the sources",
            "bibliography: [a.bib]",
            "bibliography:\n  - a.bib",
            "bibliography:\n- 'a.bib'\n",
            "bibliography:\n  a.bib",
        ] {
            assert_eq!(read(value), ["a.bib"], "{value}");
        }
        assert_eq!(read("bibliography: [a.bib, \"b#c.json\"]"), ["a.bib", "b#c.json"]);
        assert_eq!(read("bibliography:\n  # two\n  - a.bib\n  - b.bib"), ["a.bib", "b.bib"]);
        assert_eq!(read("abc: 1"), none);
        assert_eq!(read("  bibliography: nested.bib"), none);
        assert_eq!(of_document("bibliography: a.bib"), none);
        assert_eq!(of_document("---\ntitle: A\n---\nbibliography: a.bib"), none);
        assert_eq!(of_document(""), none);
    }

    #[test]
    fn a_file_is_next_to_the_document_or_in_the_project() {
        for (folder, file, expected) in [
            ("/p/text", "a.bib", "/p/text/a.bib"),
            ("/p/text", "../a.bib", "/p/a.bib"),
            ("/p/text", "./b/a.bib", "/p/text/b/a.bib"),
            ("/p/text", "/b/a.bib", "/p/b/a.bib"),
            (r"C:\p\text", "../b/a.bib", r"C:\p\b\a.bib"),
            (r"C:\p", r"D:\a.bib", r"D:\a.bib"),
            ("/", "../../a.bib", "/a.bib"),
        ] {
            assert_eq!(resolve(folder, Some("/p"), file), expected);
        }
        assert_eq!(resolve("/p", None, "/b/a.bib"), "/b/a.bib");
    }
}
