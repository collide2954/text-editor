use std::path::Path;
use std::sync::Arc;

use text_editor_plugin::{
    CodeFile, GrammarFiles, Manifest, Package, Rules, ServerProgram, TagSyntax, TestCommands,
    sha256,
};
use text_editor_protocol::{Language, PluginVersion};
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
    /// Whether the parser starts again after a fault that ends the tree.
    pub resumes: bool,
    /// The language of the files that the grammar is for.
    pub language: Language,
    /// The extensions of these files. Without extensions and names, the grammar is for all files of
    /// its plugin.
    extensions: Option<Vec<String>>,
    filenames: Vec<String>,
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
            resumes: files.resume,
            language: language(&package.manifest, Some(files)),
            extensions: files.extensions.clone(),
            filenames: files.filenames.clone(),
        })
    }

    fn takes(&self, extension: Option<&str>) -> bool {
        match &self.extensions {
            Some(own) => own.iter().any(|own| Some(own.as_str()) == extension),
            None => self.filenames.is_empty(),
        }
    }
}

fn language(manifest: &Manifest, grammar: Option<&GrammarFiles>) -> Language {
    let Rules { name, comment, comment_end, indent, block, block_text, item, prose } =
        manifest.rules(grammar);
    let tags = grammar.and_then(|grammar| grammar.tags);
    Language {
        name: name.to_owned(),
        comment: comment.map(ToOwned::to_owned),
        comment_end: comment_end.map(ToOwned::to_owned),
        indent: indent.map(ToOwned::to_owned),
        block,
        block_text: block_text.to_vec(),
        item,
        is_prose: prose,
        tags: tags.map(|tags| match tags {
            TagSyntax::Html => Tags::Html,
            TagSyntax::Jsx => Tags::Jsx,
        }),
    }
}

fn extension(path: &Path) -> Option<&str> {
    path.extension()?.to_str()
}

fn has_name(names: &[String], path: &Path) -> bool {
    let own = path.file_name().and_then(|name| name.to_str());
    own.is_some_and(|own| names.iter().any(|name| name == own))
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
    filenames: Vec<String>,
    /// The language of a file without a grammar.
    language: Language,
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
            Grammar::read(&package, files, tests.filter(|_| !files.is_inner()), inner).map(Arc::new)
        };
        let files = &package.manifest.grammars;
        let plain = files.iter().filter(|files| files.injections.is_none());
        let inner = plain.map(|files| read(files, Vec::new())).collect::<Result<Vec<_>, _>>()?;
        let mut plain = inner.iter();
        let grammars = files.iter().map(|files| {
            let own = if files.injections.is_none() { plain.next() } else { None };
            own.map_or_else(|| read(files, inner.clone()), |own| Ok(Arc::clone(own)))
        });
        let grammars = grammars.collect::<Result<_, _>>()?;
        let language = language(&package.manifest, None);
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
            filenames: manifest.filenames,
            language,
            grammars,
            servers: manifest.servers,
            runner,
            tests: manifest.tests,
            code: manifest.code,
        })
    }

    /// Whether the plugin is for files with the extension of a path.
    pub fn takes(&self, path: &Path) -> bool {
        extension(path).is_some_and(|extension| self.extensions.iter().any(|own| own == extension))
    }

    /// Whether the plugin is for files with exactly this name.
    pub fn takes_name(&self, path: &Path) -> bool {
        has_name(&self.filenames, path)
    }

    /// Returns the index of the grammar for a file. The name of the file takes precedence over its
    /// extension.
    pub fn grammar(&self, path: &Path) -> Option<usize> {
        let mut grammars = self.grammars.iter();
        let named = grammars.clone().position(|grammar| has_name(&grammar.filenames, path));
        named.or_else(|| grammars.position(|grammar| grammar.takes(extension(path))))
    }

    pub fn language(&self, path: &Path) -> &Language {
        self.grammar(path).map_or(&self.language, |index| &self.grammars[index].language)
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

    pub fn toml_json_yaml() -> Plugin {
        read("toml-json-yaml")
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
