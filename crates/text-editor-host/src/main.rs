use std::env::{args_os, current_exe};
use std::io::{self, BufReader, stdin, stdout};
use std::process::ExitCode;

use text_editor_host::{run_in_background, serve};
use text_editor_plugin::data_folder;

const USAGE: &str = "Usage: text-editor-host [background]";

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
    let words: Vec<_> = args_os().skip(1).collect();
    match words.as_slice() {
        [] => {}
        [word] if word == "background" => return run_in_background(&data_folder()?),
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
    }
    let (mut reader, mut writer) = (BufReader::new(stdin()), stdout());
    serve(&data_folder()?, &current_exe()?, &mut reader, &mut writer)
}
