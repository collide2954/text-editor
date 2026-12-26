#![allow(dead_code, reason = "each test program uses a part of it")]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use text_editor_plugin::{Package, pack, pack_folder, sha256};
use text_editor_protocol::{Call, FromHost, PluginVersion, Project, Request, VERSION, read, write};

const FOLDER: &str = "../../plugins/rust";

/// The package of the Rust plugin of this repository.
pub fn rust() -> Vec<u8> {
    pack_folder(Path::new(FOLDER)).unwrap().1
}

/// The package of the Go plugin of this repository.
pub fn go() -> Vec<u8> {
    pack_folder(Path::new("../../plugins/go")).unwrap().1
}

/// The package of the Python plugin of this repository.
pub fn python() -> Vec<u8> {
    pack_folder(Path::new("../../plugins/python")).unwrap().1
}

/// The package of a plugin of this repository.
pub fn plugin(id: &str) -> Vec<u8> {
    pack_folder(&Path::new("../../plugins").join(id)).unwrap().1
}

/// A Rust plugin with another version, program and rules for its colors.
pub fn variant(version: &str, program: &str, highlights: &str) -> Vec<u8> {
    let manifest = format!(
        "id = 'rust'\nname = 'Rust'\nversion = '{version}'\ninterface = '1'\nextensions = ['rs']\n\
         [grammar]\nname = 'rust'\nwasm = 'a.wasm'\nhighlights = 'a.scm'\n\
         [server]\nprogram = '{program}'\nlanguage = 'rust'\nroots = []\n"
    );
    let wasm = fs::read(format!("{FOLDER}/grammar/tree-sitter-rust.wasm")).unwrap();
    let files =
        [("plugin.toml", manifest.into_bytes()), ("a.wasm", wasm), ("a.scm", highlights.into())];
    let files: BTreeMap<_, _> = files.map(|(name, file)| (name.to_owned(), file)).into();
    pack(&files).unwrap().1
}

/// A Rust plugin with nothing but its name and perhaps a comment sign.
pub fn bare(version: &str, comment: Option<&str>) -> Vec<u8> {
    let comment = comment.map_or_default(|sign| format!("comment = '{sign}'\n"));
    let manifest = format!(
        "id = 'rust'\nname = 'Rust'\nversion = '{version}'\ninterface = '1'\n\
         extensions = ['rs']\n{comment}"
    );
    pack(&[("plugin.toml".to_owned(), manifest.into_bytes())].into()).unwrap().1
}

pub fn version(package: &[u8]) -> PluginVersion {
    let manifest = Package::read(package).unwrap().manifest;
    let version = manifest.version.to_string();
    PluginVersion { id: manifest.id, version, sha256: sha256(package), file: None }
}

/// The calls that bring one plugin to a host.
pub fn bring(package: &[u8]) -> [Call; 2] {
    let active = vec![version(package)];
    [Call::Plugins { active }, Call::Package { bytes: package.to_vec() }]
}

/// The calls that bring a plugin from another file than its release.
pub fn bring_file(package: &[u8]) -> [Call; 2] {
    let active = vec![PluginVersion { file: Some("/a/code.wasm".into()), ..version(package) }];
    [Call::Plugins { active }, Call::Package { bytes: package.to_vec() }]
}

/// The call that trusts a folder with its subfolders.
pub fn trust(folder: &Path) -> Call {
    let folder = folder.to_str().unwrap().into();
    Call::Trust { project: Project { folder, has_subfolders: true } }
}

/// The path of the host of this build.
pub const HOST: &str = env!("CARGO_BIN_EXE_text-editor-host");

/// Greets a host, makes the calls and returns all that it says until it ends.
pub fn talk(data: &Path, calls: Vec<Call>) -> Vec<FromHost> {
    let mut input = Vec::new();
    let calls = std::iter::once(Call::Hello { version: VERSION }).chain(calls);
    for (id, call) in (0..).zip(calls) {
        write(&mut input, &Request { id, call }).unwrap();
    }
    let mut output = Vec::new();
    text_editor_host::serve(data, Path::new(HOST), &mut input.as_slice(), &mut output).unwrap();
    let mut reader = output.as_slice();
    std::iter::from_fn(|| read(&mut reader).unwrap()).collect()
}

/// Creates a Python environment with an empty file as its interpreter, and returns the folder with
/// its programs.
pub fn environment(folder: &Path) -> PathBuf {
    let (programs, python) =
        if cfg!(windows) { ("Scripts", "python.exe") } else { ("bin", "python") };
    let programs = folder.join(programs);
    fs::create_dir_all(&programs).unwrap();
    fs::write(programs.join(python), "").unwrap();
    fs::write(folder.join("pyvenv.cfg"), "").unwrap();
    programs
}
