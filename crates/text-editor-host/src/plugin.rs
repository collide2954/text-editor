use std::path::Path;
use std::sync::Arc;

use text_editor_plugin::{CodeFile, Interpreter, Package, ServerProgram, TestCommands, sha256};
use text_editor_protocol::PluginVersion;

use crate::allowed::holder;

/// A tree-sitter parser in WebAssembly, with its queries.
#[derive(Debug)]
pub struct Grammar {
    pub name: String,
    pub wasm: Vec<u8>,
    pub highlights: String,
    /// The query that finds the tests in a file.
    pub tests: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    /// The SHA-256 of the package.
    pub hash: [u8; 32],
    /// The name under which the approvals of the user are stored.
    pub holder: String,
    extensions: Vec<String>,
    pub comment: Option<String>,
    pub indent: Option<String>,
    pub block: Option<char>,
    pub grammar: Option<Arc<Grammar>>,
    pub servers: Vec<ServerProgram>,
    pub interpreter: Option<Interpreter>,
    pub tests: Option<TestCommands>,
    pub code: Option<CodeFile>,
}

impl Plugin {
    pub fn read(bytes: &[u8], version: &PluginVersion) -> Result<Self, String> {
        let package = Package::read(bytes)?;
        if package.manifest.id != version.id {
            return Err(format!("its package contains the plugin {}", package.manifest.id));
        }
        let tests = package.manifest.tests.as_ref();
        let tests = tests.map(|tests| package.text(&tests.query)).transpose()?;
        let grammar = package.manifest.grammar.as_ref().map(|files| {
            Ok::<_, String>(Arc::new(Grammar {
                name: files.name.clone(),
                wasm: package.file(&files.wasm)?.to_vec(),
                highlights: package.text(&files.highlights)?.to_owned(),
                tests: tests.map(ToOwned::to_owned),
            }))
        });
        let grammar = grammar.transpose()?;
        let manifest = package.manifest;
        Ok(Self {
            id: manifest.id,
            name: manifest.name,
            hash: sha256(bytes),
            holder: holder(version),
            extensions: manifest.extensions,
            comment: manifest.comment,
            indent: manifest.indent,
            block: manifest.block,
            grammar,
            servers: manifest.servers,
            interpreter: manifest.interpreter,
            tests: manifest.tests,
            code: manifest.code,
        })
    }

    pub fn takes(&self, path: &Path) -> bool {
        let extension = path.extension().and_then(|extension| extension.to_str());
        extension.is_some_and(|extension| self.extensions.iter().any(|own| own == extension))
    }

    /// Returns the names of the files that mark the root folder of a project.
    pub fn roots(&self) -> &[String] {
        let mut roots = self.servers.iter().map(|server| server.roots.as_slice());
        roots.find(|roots| !roots.is_empty()).unwrap_or_default()
    }
}

#[cfg(test)]
pub mod tests {
    use std::ops::Range;

    use text_editor_plugin::pack_folder;
    use wasmparser::{KnownCustom, Name, Parser, Payload, TypeRef};

    use super::*;

    /// The Rust plugin of this repository.
    pub fn rust() -> Plugin {
        let (package, packed) = pack_folder(Path::new("../../plugins/rust")).unwrap();
        let id = package.manifest.id;
        Plugin::read(&packed, &PluginVersion { id, ..PluginVersion::default() }).unwrap()
    }

    /// The same plugin with a scanner that never returns.
    pub fn hanging() -> Plugin {
        // No variables, a loop that starts again, and nothing.
        with_scanner(&[0, 3, 0x40, 0x0c, 0, 0x0b, 0])
    }

    /// The same plugin with a scanner that fails.
    pub fn failing() -> Plugin {
        // No variables, and code that must not run.
        with_scanner(&[0, 0])
    }

    fn with_scanner(code: &[u8]) -> Plugin {
        let mut plugin = rust();
        let grammar = Arc::get_mut(plugin.grammar.as_mut().unwrap()).unwrap();
        let body = scanner(&grammar.wasm);
        grammar.wasm[body.clone()].fill(1);
        grammar.wasm[body.start..body.start + code.len()].copy_from_slice(code);
        grammar.wasm[body.end - 1] = 0x0b;
        plugin
    }

    /// Where the code of the function is that finds the special names of the language.
    fn scanner(wasm: &[u8]) -> Range<usize> {
        let (mut imported, mut wanted, mut bodies) = (0, 0, Vec::new());
        for part in Parser::new(0).parse_all(wasm) {
            match part.unwrap() {
                Payload::ImportSection(imports) => {
                    let imports = imports.into_imports().map(Result::unwrap);
                    let functions = imports.filter(|import| matches!(import.ty, TypeRef::Func(_)));
                    imported = functions.count();
                }
                Payload::CustomSection(custom) => {
                    let KnownCustom::Name(parts) = custom.as_known() else { continue };
                    for part in parts {
                        let Name::Function(names) = part.unwrap() else { continue };
                        let mut names = names.into_iter().map(Result::unwrap);
                        let scan = names.find(|naming| naming.name.ends_with("_scanner_scan"));
                        wanted = scan.unwrap().index as usize;
                    }
                }
                Payload::CodeSectionEntry(body) => bodies.push(body.range()),
                _ => {}
            }
        }
        bodies.swap_remove(wanted - imported)
    }

    #[test]
    fn a_plugin_takes_the_files_that_it_names() {
        let plugin = rust();
        assert!(plugin.takes(Path::new("/a/main.rs")));
        assert!(!plugin.takes(Path::new("/a/main.r")) && !plugin.takes(Path::new("rs")));
    }
}
