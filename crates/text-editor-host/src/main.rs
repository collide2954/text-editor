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
    #[cfg(windows)]
    keep_streams()?;
    let (mut reader, mut writer) = (BufReader::new(stdin()), stdout());
    serve(&data_folder()?, &current_exe()?, &mut reader, &mut writer)
}

/// Replaces the standard streams with copies that no other process inherits. On Windows, the background
/// host would otherwise keep them open, and the window would wait for their end.
#[cfg(windows)]
fn keep_streams() -> io::Result<()> {
    use filedescriptor::{FileDescriptor, StdioDescriptor};

    // Each call returns the original stream, which closes here.
    FileDescriptor::redirect_stdio(&stdin(), StdioDescriptor::Stdin)
        .and_then(|_| FileDescriptor::redirect_stdio(&stdout(), StdioDescriptor::Stdout))
        .and_then(|_| FileDescriptor::redirect_stdio(&io::stderr(), StdioDescriptor::Stderr))
        .map(drop)
        .map_err(io::Error::other)
}
