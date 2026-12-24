use std::env;
use std::io::{self, BufReader, ErrorKind, stdin, stdout};
use std::process::ExitCode;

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
    // Tests keep their data away from that of the user.
    let data = match env::var_os("TEXT_EDITOR_DATA") {
        Some(folder) => folder.into(),
        None => env::home_dir().ok_or(ErrorKind::NotFound)?.join(".local/share/text-editor"),
    };
    text_editor_host::serve(&data, &mut BufReader::new(stdin()), &mut stdout())
}
