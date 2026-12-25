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
    /// The Python that runs the cells of its files.
    pub kernel: Option<String>,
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
            kernel: manifest.kernel.map(|kernel| python(kernel.program)),
        })
    }

    pub fn takes(&self, path: &Path) -> bool {
        let extension = path.extension().and_then(|extension| extension.to_str());
        extension.is_some_and(|extension| self.extensions.iter().any(|own| own == extension))
    }

    /// Whether the plugin wants to run a program.
    pub fn runs(&self, program: &str) -> bool {
        let server = self.server.as_ref().map(|server| &server.program);
        server.into_iter().chain(&self.kernel).any(|own| own == program)
    }
}

/// Python for Windows has no program with the number.
fn python(program: String) -> String {
    if cfg!(windows) && program == "python3" { "python".into() } else { program }
}

#[cfg(test)]
pub mod tests {
    use std::ops::Range;

    use text_editor_plugin::pack_folder;
    use wasmparser::{KnownCustom, Name, Parser, Payload, TypeRef};

    use super::*;

    /// The Rust plugin of this repository.
    pub fn rust() -> Plugin {
        Plugin::read(&pack_folder(Path::new("../../plugins/rust")).unwrap().1).unwrap()
    }

    /// The same plugin with a scanner that never returns.
    pub fn hanging() -> Plugin {
        let mut plugin = rust();
        let grammar = Arc::get_mut(plugin.grammar.as_mut().unwrap()).unwrap();
        let body = scanner(&grammar.wasm);
        // No variables, a loop that starts again, nothing, and the end.
        grammar.wasm[body.clone()].fill(1);
        grammar.wasm[body.start..body.start + 7].copy_from_slice(&[0, 3, 0x40, 0x0c, 0, 0x0b, 0]);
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
