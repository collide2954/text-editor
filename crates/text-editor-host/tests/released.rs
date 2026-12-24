//! The host with the packages of plugins that were released:
//! `TEXT_EDITOR_PLUGINS=<folder with packages> cargo test -p text-editor-host --test released -- --ignored`
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::path::Path;
use std::{env, fs};

use shared::{bring, talk};
use text_editor_plugin::Package;
use text_editor_protocol::{Call, Event, FromHost};

#[test]
#[ignore = "it needs downloaded packages"]
fn each_released_plugin_works_with_this_host() {
    let folder = env::var("TEXT_EDITOR_PLUGINS").unwrap();
    let mut plugins = 0;
    for file in fs::read_dir(folder).unwrap() {
        let bytes = fs::read(file.unwrap().path()).unwrap();
        let manifest = Package::read(&bytes).unwrap().manifest;
        println!("{} {}", manifest.id, manifest.version);
        for extension in &manifest.extensions {
            check(&bytes, extension, manifest.grammar.is_some());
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
    let is_color = |message: &FromHost| matches!(message, FromHost::Event(Event::Colors { .. }));
    assert_eq!(said.iter().any(is_color), has_colors);
}

fn with_file(folder: &Path, package: &[u8], extension: &str) -> Vec<Call> {
    let path = folder.join(format!("a.{extension}"));
    fs::write(&path, "a\n").unwrap();
    let mut calls = bring(package).to_vec();
    calls.push(Call::Open { path: path.to_str().unwrap().into() });
    calls
}
