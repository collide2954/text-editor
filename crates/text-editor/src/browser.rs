use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::{fs, io, thread};

use iced::futures::channel::oneshot::{Receiver, channel};
use tempfile::{Builder, TempDir};
use text_editor_interface::PageFormat;

/// The program of the desktop that opens a file with its default program.
const OPENER: &str = if cfg!(windows) {
    "explorer.exe"
} else if cfg!(target_os = "macos") {
    "open"
} else {
    "xdg-open"
};

/// The number of pages that are kept.
const MOST: usize = 20;

/// The last pages of the plugins, in a folder that only the user can read. The folder goes away with
/// the window.
#[derive(Debug, Default)]
pub struct Pages {
    folder: Option<TempDir>,
    /// The paths of the pages, and the number of the next one.
    files: VecDeque<PathBuf>,
    next: usize,
}

impl Pages {
    /// Stores a page, and returns its path.
    pub fn store(&mut self, format: PageFormat, content: &[u8]) -> io::Result<String> {
        let folder = match self.folder.take() {
            Some(folder) => folder,
            None => private_folder()?,
        };
        self.next += 1;
        let extension = match format {
            PageFormat::Html => "html",
            PageFormat::Pdf => "pdf",
        };
        let file = folder.path().join(format!("page-{}.{extension}", self.next));
        self.folder = Some(folder);
        fs::write(&file, content)?;
        let path = file.display().to_string();
        self.files.push_back(file);
        if self.files.len() > MOST
            && let Some(old) = self.files.pop_front()
        {
            fs::remove_file(old)?;
        }
        Ok(path)
    }
}

/// Creates a temporary folder that only the user can read. On Windows, this is the case for all
/// temporary folders of the user.
fn private_folder() -> io::Result<TempDir> {
    let mut folder = Builder::new();
    folder.prefix("text-editor-");
    #[cfg(unix)]
    folder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    folder.tempdir()
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_go_away_with_the_window() {
        let mut pages = Pages::default();
        let first = pages.store(PageFormat::Html, b"a").unwrap();
        let second = pages.store(PageFormat::Pdf, b"b").unwrap();
        assert!(first.ends_with("page-1.html") && second.ends_with("page-2.pdf"));
        assert_eq!(fs::read(&first).unwrap(), b"a");
        let folder = pages.folder.as_ref().unwrap().path().to_owned();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        }
        for _ in 0..MOST {
            pages.store(PageFormat::Html, b"").unwrap();
        }
        assert_eq!(fs::read_dir(&folder).unwrap().count(), MOST);
        assert!(!fs::exists(&first).unwrap());
        drop(pages);
        assert!(!folder.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_page_that_does_not_open_is_reported() {
        assert_eq!(run("true", "/a.html"), None);
        assert_eq!(run("false", "/a.html").unwrap(), "false could not open /a.html");
        assert!(run("/no/program", "/a.html").unwrap().starts_with("/no/program did not start: "));
    }
}
