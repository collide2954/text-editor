//! The development tasks of the repository, listed in `USAGE`.

mod grammar;
mod plugin;

use std::env;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "cargo xtask grammars check
cargo xtask grammars fetch
cargo xtask plugin pack ID FOLDER
cargo xtask plugin fits MANIFEST";

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins");
    let matching = |files| format!("{files} files match their lock file");
    let result = match arguments[..] {
        ["grammars", "check"] => grammar::check_all(&plugins).map(matching),
        ["grammars", "fetch"] => grammar::fetch_all(&plugins).map(matching),
        ["plugin", "pack", id, folder] => plugin::pack(&plugins, id, Path::new(folder)),
        ["plugin", "fits", manifest] => plugin::fits(Path::new(manifest)),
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
