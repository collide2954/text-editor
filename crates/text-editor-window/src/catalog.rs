use crate::path;

/// A plugin in this repository, with the data that the editor needs to offer its installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Known {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: &'static str,
    pub extensions: &'static [&'static str],
}

pub const ALL: &[Known] = &[
    Known { id: "adwaita", name: "Adwaita", kind: "theme", extensions: &[] },
    Known {
        id: "adwaita-mode-line",
        name: "Adwaita mode line",
        kind: "mode line",
        extensions: &[],
    },
    Known { id: "bevel", name: "Bevel", kind: "theme", extensions: &[] },
    Known { id: "bittorrent", name: "BitTorrent", kind: "torrent client", extensions: &[] },
    Known { id: "endnote", name: "EndNote", kind: "citations", extensions: &[] },
    Known { id: "github", name: "GitHub", kind: "code hosting", extensions: &[] },
    Known { id: "go", name: "Go", kind: "language", extensions: &["go"] },
    Known { id: "html", name: "HTML", kind: "language", extensions: &["html", "htm"] },
    Known { id: "http", name: "HTTP", kind: "API client", extensions: &["http", "rest"] },
    Known { id: "irc", name: "IRC", kind: "chat client", extensions: &[] },
    Known {
        id: "javascript",
        name: "JavaScript",
        kind: "language",
        extensions: &["js", "mjs", "cjs", "jsx"],
    },
    Known { id: "modus", name: "Modus", kind: "theme", extensions: &[] },
    Known { id: "pixi", name: "Pixi", kind: "package manager", extensions: &[] },
    Known { id: "python", name: "Python", kind: "language", extensions: &["py", "pyi"] },
    Known { id: "rust", name: "Rust", kind: "language", extensions: &["rs"] },
    Known { id: "spotify", name: "Remote for Spotify", kind: "music player", extensions: &[] },
    Known { id: "studio", name: "Studio", kind: "notebook", extensions: &["qmd"] },
    Known { id: "telegram", name: "Telegram", kind: "chat client", extensions: &[] },
    Known {
        id: "toml-json-yaml",
        name: "TOML, JSON and YAML",
        kind: "language",
        extensions: &["toml", "json", "geojson", "webmanifest", "jsonc", "yaml", "yml", "cff"],
    },
    Known {
        id: "typescript",
        name: "TypeScript",
        kind: "language",
        extensions: &["ts", "mts", "cts", "tsx"],
    },
    Known { id: "vim", name: "Vim", kind: "key bindings", extensions: &[] },
    Known { id: "which-key", name: "which-key", kind: "key hints", extensions: &[] },
];

/// The whole names of other files, by the ID of their plugin.
const FILENAMES: &[(&str, &[&str])] = &[(
    "toml-json-yaml",
    &[
        "Cargo.lock",
        "Pipfile",
        "pdm.lock",
        "poetry.lock",
        "uv.lock",
        "Pipfile.lock",
        "composer.lock",
        "deno.lock",
        "flake.lock",
        "bun.lock",
        "devcontainer.json",
        "jsconfig.json",
        "tsconfig.json",
        ".clang-format",
        ".clang-tidy",
        ".clangd",
        ".condarc",
        ".yamllint",
        "pixi.lock",
        "pubspec.lock",
    ],
)];

/// Returns the plugin for a file name. A whole name takes precedence over an extension.
pub fn for_file(name: &str) -> Option<Known> {
    if let Some((id, _)) = FILENAMES.iter().find(|(_, names)| names.contains(&name)) {
        return find(id).copied();
    }
    let extension = path::extension(name)?;
    let takes = |known: &&Known| known.extensions.contains(&extension);
    ALL.iter().find(takes).copied()
}

pub fn find(id: &str) -> Option<&'static Known> {
    ALL.iter().find(|known| known.id == id)
}

/// Returns the whole names of the files that a plugin is for.
pub fn filenames(id: &str) -> &'static [&'static str] {
    FILENAMES.iter().find(|(own, _)| *own == id).map_or(&[], |(_, names)| names)
}

/// Returns the display name of a plugin, or its ID if the plugin is not in the list.
pub fn name(id: &str) -> &str {
    find(id).map_or(id, |known| known.name)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use text_editor_plugin::{Manifest, plugin_folders};

    use super::*;

    #[test]
    fn the_catalog_has_each_plugin_of_this_repository() {
        let mut folders = 0;
        for folder in plugin_folders(Path::new("../../plugins")).unwrap() {
            let text = fs::read_to_string(folder.join("plugin.toml")).unwrap();
            let manifest = Manifest::read(&text).unwrap();
            let known = ALL.iter().find(|known| known.id == manifest.id).unwrap();
            assert_eq!(
                (known.name, known.extensions),
                (&*manifest.name, {
                    let extensions: Vec<_> =
                        manifest.extensions.iter().map(String::as_str).collect();
                    &*extensions.leak()
                })
            );
            assert_eq!(filenames(known.id), manifest.filenames);
            folders += 1;
        }
        assert_eq!(ALL.len(), folders);
    }

    #[test]
    fn a_file_is_known_by_its_name() {
        for name in ["Cargo.lock", ".clang-format", "Cargo.toml", "package.json", "tsconfig.json"] {
            assert_eq!(for_file(name).unwrap().id, "toml-json-yaml", "{name}");
        }
        for name in ["cargo.lock", "a.lock", ".prettierrc", "a.ipynb", "Pipfile.txt"] {
            assert_eq!(for_file(name), None, "{name}");
        }
    }

    #[test]
    fn a_file_is_known_by_its_extension() {
        assert_eq!(for_file("main.rs").unwrap().id, "rust");
        assert_eq!(for_file("main.go").unwrap().id, "go");
        assert_eq!(for_file("main.pyi").unwrap().id, "python");
        for name in ["main.rs.txt", "rs", ".rs", ""] {
            assert_eq!(for_file(name), None, "{name}");
        }
    }
}
