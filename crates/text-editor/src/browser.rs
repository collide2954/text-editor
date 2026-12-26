use std::process::{Command, Stdio};
use std::thread;

use iced::futures::channel::oneshot::{Receiver, channel};

/// The program of the desktop that opens a file with its default program.
const OPENER: &str = if cfg!(windows) {
    "explorer.exe"
} else if cfg!(target_os = "macos") {
    "open"
} else {
    "xdg-open"
};

/// Opens a page in the browser from a separate thread. Sends the reason if that fails.
pub fn open(path: String) -> Receiver<Option<String>> {
    let (sender, result) = channel();
    thread::spawn(move || {
        let _ = sender.send(run(OPENER, &path));
    });
    result
}

fn run(opener: &str, path: &str) -> Option<String> {
    let mut command = Command::new(opener);
    command.arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    match command.status() {
        // `explorer.exe` always reports an error.
        Ok(status) if status.success() || cfg!(windows) => None,
        Ok(_) => Some(format!("{opener} could not open {path}")),
        Err(error) => Some(format!("{opener} did not start: {error}")),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_page_that_does_not_open_is_reported() {
        assert_eq!(run("true", "/a.html"), None);
        assert_eq!(run("false", "/a.html").unwrap(), "false could not open /a.html");
        assert!(run("/no/program", "/a.html").unwrap().starts_with("/no/program did not start: "));
    }
}
