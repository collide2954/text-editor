use std::path::Path;

use serde::Deserialize;

/// The files of a plugin that comes with the host.
struct Bundle {
    manifest: &'static str,
    files: &'static [(&'static str, &'static [u8])],
}

const BUNDLES: [Bundle; 1] = [Bundle {
    manifest: include_str!("../../../plugins/rust/plugin.toml"),
    files: &[
        (
            "grammar/tree-sitter-rust.wasm",
            include_bytes!("../../../plugins/rust/grammar/tree-sitter-rust.wasm"),
        ),
        ("grammar/highlights.scm", include_bytes!("../../../plugins/rust/grammar/highlights.scm")),
    ],
}];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    name: String,
    extensions: Vec<String>,
    grammar: Option<GrammarFiles>,
    server: Option<ServerProgram>,
}

/// A language server. The user has to allow its program first.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerProgram {
    pub program: String,
    pub language: String,
    /// The names that mark the folder of a project, with the most important one first.
    pub roots: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrammarFiles {
    name: String,
    wasm: String,
    highlights: String,
}

/// A parser in WebAssembly with the rules that name the parts of its tree.
#[derive(Clone, Debug)]
pub struct Grammar {
    pub name: String,
    pub wasm: &'static [u8],
    pub highlights: &'static str,
}

#[derive(Clone, Debug)]
pub struct Plugin {
    pub name: String,
    extensions: Vec<String>,
    pub grammar: Option<Grammar>,
    pub server: Option<ServerProgram>,
}

impl Plugin {
    fn load(bundle: &Bundle) -> Result<Self, String> {
        let manifest: Manifest =
            toml::from_str(bundle.manifest).map_err(|error| error.to_string())?;
        let file = |name: &str| {
            let found = bundle.files.iter().find(|(known, _)| *known == name);
            found.map(|(_, bytes)| *bytes).ok_or_else(|| format!("{name} is missing"))
        };
        let grammar = manifest.grammar.map(|files| {
            let highlights = std::str::from_utf8(file(&files.highlights)?);
            Ok::<_, String>(Grammar {
                name: files.name,
                wasm: file(&files.wasm)?,
                highlights: highlights.map_err(|error| error.to_string())?,
            })
        });
        Ok(Self {
            name: manifest.name,
            extensions: manifest.extensions,
            grammar: grammar.transpose()?,
            server: manifest.server,
        })
    }

    pub fn takes(&self, path: &Path) -> bool {
        let extension = path.extension().and_then(|extension| extension.to_str());
        extension.is_some_and(|extension| self.extensions.iter().any(|own| own == extension))
    }
}

/// The plugins that come with the host, or what is wrong with one.
pub fn bundled() -> Vec<Result<Plugin, String>> {
    BUNDLES.iter().map(Plugin::load).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_bundled_plugin_loads() {
        for plugin in bundled() {
            assert!(plugin.is_ok(), "{plugin:?}");
        }
    }

    #[test]
    fn a_plugin_takes_the_files_that_it_names() {
        let plugins: Vec<_> = bundled().into_iter().flatten().collect();
        assert!(plugins[0].takes(Path::new("/a/main.rs")));
        assert!(!plugins[0].takes(Path::new("/a/main.r")) && !plugins[0].takes(Path::new("rs")));
    }
}
