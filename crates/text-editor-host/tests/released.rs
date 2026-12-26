//! The host with the packages of plugins that were released:
//! `TEXT_EDITOR_PLUGINS=<folder with packages> cargo test -p text-editor-host --test released -- --ignored`
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::path::Path;
use std::{env, fs};

use shared::{bring, talk};
use text_editor_host::check_code;
use text_editor_plugin::Package;
use text_editor_protocol::{Call, Event, FromHost};

/// A text for each extension that a plugin takes, with something to color if the plugin has a grammar.
const SAMPLES: [(&str, &str); 25] = [
    ("cff", "title: a\n"),
    ("cjs", "// a\n"),
    ("cts", "let a: string;\n"),
    ("geojson", "{ \"a\": 1 }\n"),
    ("go", "// a\npackage a\n"),
    ("htm", "<p>a</p>\n"),
    ("html", "<script>let a;</script>\n"),
    ("http", "# a\nGET http://a\n"),
    ("js", "let a = <b />;\n"),
    ("jsx", "let a = <b />;\n"),
    ("json", "{ \"a\": 1 }\n"),
    ("jsonc", "// a\n"),
    ("mjs", "// a\n"),
    ("mts", "let a: string;\n"),
    ("py", "# a\ndef a(): pass\n"),
    ("pyi", "# a\ndef a(): ...\n"),
    ("qmd", "```{python}\n1 + 1\n```\n"),
    ("rest", "# a\nGET http://a\n"),
    ("rs", "// a\nfn a() {}\n"),
    ("toml", "a = 1\n"),
    ("ts", "let a = <string>b;\n"),
    ("tsx", "let a: b = <c />;\n"),
    ("webmanifest", "{ \"a\": 1 }\n"),
    ("yaml", "a: 1\n"),
    ("yml", "a: 1\n"),
];

#[test]
#[ignore = "it needs downloaded packages"]
fn each_released_plugin_works_with_this_host() {
    let folder = env::var("TEXT_EDITOR_PLUGINS").unwrap();
    let mut plugins = 0;
    for file in fs::read_dir(folder).unwrap() {
        let bytes = fs::read(file.unwrap().path()).unwrap();
        let package = Package::read(&bytes).unwrap();
        let manifest = &package.manifest;
        println!("{} {}", manifest.id, manifest.version);
        for extension in &manifest.extensions {
            check(&bytes, extension, !manifest.grammars.is_empty());
        }
        if let Some(code) = &manifest.code {
            assert_eq!(check_code(package.file(&code.wasm).unwrap()), Ok(()));
        }
        plugins += 1;
    }
    assert!(plugins > 0);
}

fn check(package: &[u8], extension: &str, has_colors: bool) {
    let data = tempfile::tempdir().unwrap();
    let said = talk(data.path(), with_file(data.path(), package, extension));
    let is_notice = |message: &&FromHost| matches!(message, FromHost::Event(Event::Notice(_)));
    assert_eq!(said.iter().find(is_notice), None);
    let is_colored = |message: &FromHost| match message {
        FromHost::Event(Event::Colors { lines, .. }) => lines.iter().any(|line| !line.is_empty()),
        _ => false,
    };
    assert_eq!(said.iter().any(is_colored), has_colors);
}

fn with_file(folder: &Path, package: &[u8], extension: &str) -> Vec<Call> {
    let path = folder.join(format!("a.{extension}"));
    let sample = SAMPLES.iter().find(|(own, _)| *own == extension);
    let (_, text) = sample.unwrap_or_else(|| panic!("SAMPLES has no text for .{extension}"));
    fs::write(&path, text).unwrap();
    let mut calls = bring(package).to_vec();
    calls.push(Call::Open { path: path.to_str().unwrap().into() });
    calls
}
