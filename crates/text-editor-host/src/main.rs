use std::io::{BufReader, stdin, stdout};
use std::process::ExitCode;

fn main() -> ExitCode {
    match text_editor_host::serve(&mut BufReader::new(stdin()), &mut stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("text-editor-host: {error}");
            ExitCode::FAILURE
        }
    }
}
