use std::io::{self, BufReader, stdin, stdout};
use std::process::ExitCode;

use text_editor_plugin::data_folder;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("text-editor-host: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> io::Result<()> {
    text_editor_host::serve(&data_folder()?, &mut BufReader::new(stdin()), &mut stdout())
}
