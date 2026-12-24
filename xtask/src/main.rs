//! Tasks of the repository: `cargo xtask grammars check` and `cargo xtask grammars fetch`.

mod grammar;

use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins");
    let result = match arguments[..] {
        ["grammars", "check"] => grammar::check_all(&plugins),
        ["grammars", "fetch"] => grammar::fetch_all(&plugins),
        _ => Err("use `cargo xtask grammars check` or `cargo xtask grammars fetch`".into()),
    };
    match result {
        Ok(files) => {
            println!("{files} files match their lock");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
