use std::path::Path;
use std::sync::Arc;

use text_editor_plugin::{
    CodeFile, GrammarFiles, Package, ServerProgram, TagSyntax, TestCommands, sha256,
};
use text_editor_protocol::PluginVersion;
use text_editor_text::Tags;

use crate::allowed::holder;
use crate::console::Runner;

/// A tree-sitter parser in WebAssembly, with its queries.
#[derive(Debug)]
pub struct Grammar {
    pub name: String,
    pub wasm: Vec<u8>,
    pub highlights: String,
    /// The query that finds the tests in a file.
    pub tests: Option<String>,
    /// The query that finds code in the languages of the `inner` grammars.
    pub injections: Option<String>,
    pub inner: Vec<Arc<Self>>,
    pub tags: Option<Tags>,
    /// The extensions of the files that the grammar is for, or `None` for all files of its plugin.
    extensions: Option<Vec<String>>,
}

impl Grammar {
    fn read(
        package: &Package,
        files: &GrammarFiles,
        tests: Option<&str>,
        inner: Vec<Arc<Self>>,
    ) -> Result<Self, String> {
        let highlights = files.highlights.iter().map(|name| package.text(name));
        let injections = files.injections.as_ref().map(|name| package.text(name)).transpose()?;
        Ok(Self {
            name: files.name.clone(),
            wasm: package.file(&files.wasm)?.to_vec(),
            highlights: highlights.collect::<Result<Vec<_>, _>>()?.join("\n"),
            tests: tests.map(ToOwned::to_owned),
            injections: injections.map(ToOwned::to_owned),
            inner,
            tags: files.tags.map(|tags| match tags {
                TagSyntax::Html => Tags::Html,
                TagSyntax::Jsx => Tags::Jsx,
            }),
            extensions: files.extensions.clone(),
        })
    }

    fn takes(&self, extension: &str) -> bool {
        self.extensions.as_ref().is_none_or(|own| own.iter().any(|own| own == extension))
    }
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
    pub comment_end: Option<String>,
    pub indent: Option<String>,
    pub block: Option<char>,
    pub grammars: Vec<Arc<Grammar>>,
    pub servers: Vec<ServerProgram>,
    pub runner: Option<Arc<Runner>>,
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
        let read = |files: &GrammarFiles, inner| {
            // The query for tests is not for code inside another language.
            let is_inner = files.extensions.as_ref().is_some_and(Vec::is_empty);
            Grammar::read(&package, files, tests.filter(|_| !is_inner), inner).map(Arc::new)
        };
        let files = &package.manifest.grammars;
        let plain = files.iter().filter(|files| files.injections.is_none());
        let inner = plain.map(|files| read(files, Vec::new())).collect::<Result<Vec<_>, _>>()?;
        let grammars = files.iter().map(|files| {
            let own = inner.iter().find(|own| files.injections.is_none() && own.name == files.name);
            own.map_or_else(|| read(files, inner.clone()), |own| Ok(Arc::clone(own)))
        });
        let grammars = grammars.collect::<Result<_, _>>()?;
        let manifest = package.manifest;
        let runner = manifest
            .interpreter
            .map(|interpreter| Arc::new(Runner { name: manifest.name.clone(), interpreter }));
        Ok(Self {
            id: manifest.id,
            name: manifest.name,
            hash: sha256(bytes),
            holder: holder(version),
            extensions: manifest.extensions,
            comment: manifest.comment,
            comment_end: manifest.comment_end,
            indent: manifest.indent,
            block: manifest.block,
            grammars,
            servers: manifest.servers,
            runner,
            tests: manifest.tests,
            code: manifest.code,
        })
    }

    pub fn takes(&self, path: &Path) -> bool {
        let extension = path.extension().and_then(|extension| extension.to_str());
        extension.is_some_and(|extension| self.extensions.iter().any(|own| own == extension))
    }

    /// Returns the index of the grammar for a file.
    pub fn grammar(&self, path: &Path) -> Option<usize> {
        let extension = path.extension().and_then(|extension| extension.to_str())?;
        self.grammars.iter().position(|grammar| grammar.takes(extension))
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
        read("rust")
    }

    pub fn html() -> Plugin {
        read("html")
    }

    fn read(id: &str) -> Plugin {
        let (package, packed) =
            pack_folder(&Path::new("../../plugins/languages").join(id)).unwrap();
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
        let grammar = Arc::get_mut(&mut plugin.grammars[0]).unwrap();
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
