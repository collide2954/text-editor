use std::path::Path;
use std::sync::Arc;

use text_editor_plugin::{Package, ServerProgram, sha256};

/// A parser in WebAssembly with the rules that name the parts of its tree.
#[derive(Debug)]
pub struct Grammar {
    pub name: String,
    pub wasm: Vec<u8>,
    pub highlights: String,
}

#[derive(Clone, Debug)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    /// The SHA-256 of its package.
    pub hash: [u8; 32],
    extensions: Vec<String>,
    pub grammar: Option<Arc<Grammar>>,
    pub server: Option<ServerProgram>,
}

impl Plugin {
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let package = Package::read(bytes)?;
        let grammar = package.manifest.grammar.as_ref().map(|files| {
            Ok::<_, String>(Arc::new(Grammar {
                name: files.name.clone(),
                wasm: package.file(&files.wasm)?.to_vec(),
                highlights: package.text(&files.highlights)?.to_owned(),
            }))
        });
        let grammar = grammar.transpose()?;
        let manifest = package.manifest;
        Ok(Self {
            id: manifest.id,
            name: manifest.name,
            hash: sha256(bytes),
            extensions: manifest.extensions,
            grammar,
            server: manifest.server,
        })
    }

    pub fn takes(&self, path: &Path) -> bool {
        let extension = path.extension().and_then(|extension| extension.to_str());
        extension.is_some_and(|extension| self.extensions.iter().any(|own| own == extension))
    }
}

#[cfg(test)]
pub mod tests {
    use text_editor_plugin::pack_folder;

    use super::*;

    /// The Rust plugin of this repository.
    pub fn rust() -> Plugin {
        Plugin::read(&pack_folder(Path::new("../../plugins/rust")).unwrap().1).unwrap()
    }

    #[test]
    fn a_plugin_takes_the_files_that_it_names() {
        let plugin = rust();
        assert!(plugin.takes(Path::new("/a/main.rs")));
        assert!(!plugin.takes(Path::new("/a/main.r")) && !plugin.takes(Path::new("rs")));
    }
}
