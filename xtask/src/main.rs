//! The development tasks of the repository, listed in `USAGE`.

mod grammar;
mod icons;
mod plugin;
mod prose;
mod source;

use std::env;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "cargo xtask grammars check
cargo xtask grammars fetch
cargo xtask icons
cargo xtask plugin pack ID FOLDER
cargo xtask plugin fits MANIFEST
cargo xtask prose [FOLDER]
cargo xtask source FOLDER";

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let xtask = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = xtask.parent().unwrap_or(xtask);
    let plugins = root.join("plugins");
    let matching = |files| format!("{files} files match their lock file");
    let result = match arguments[..] {
        ["grammars", "check"] => grammar::check_all(&plugins).map(matching),
        ["grammars", "fetch"] => grammar::fetch_all(&plugins).map(matching),
        ["icons"] => {
            let window = root.join("crates/text-editor");
            let count = icons::write(&window.join("icons"), &window.join("fonts/Icons.ttf"));
            count.map(|count| format!("The font has {count} icons"))
        }
        ["plugin", "pack", id, folder] => plugin::release(&plugins, id, Path::new(folder)),
        ["plugin", "fits", manifest] => plugin::fits(Path::new(manifest)),
        ["prose"] => prose::check(root, &root.with_file_name("prose-style")),
        ["prose", rules] => prose::check(root, Path::new(rules)),
        ["source", folder] => source::pack(root, Path::new(folder)),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(done) => {
            println!("{done}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
