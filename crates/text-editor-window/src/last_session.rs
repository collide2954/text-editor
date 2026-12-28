//! The files and the panes of the last session, which `restore-session` brings back.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use text_editor_text::Place;

use crate::panes::Node;

/// The files and the panes of a window. Views without a path, such as the terminal, are not a part of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastSession {
    /// The open files and listed folders. The one that was shown last is at the end.
    pub files: Vec<StoredFile>,
    pub panes: Option<Node<StoredPane>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredFile {
    pub path: String,
    pub sight: StoredSight,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPane {
    /// The index in the list of the files.
    pub file: usize,
    pub sight: StoredSight,
    pub is_current: bool,
}

/// The part of a file that a pane shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSight {
    pub cursor: Place,
    /// The start of the first visible row.
    pub start: Place,
    /// The path at the cursor in a listing, because the lines of a folder change.
    pub item: Option<String>,
}

/// The file with the last session. All windows write to the same one, so the last write counts.
#[derive(Debug)]
pub struct SessionFile {
    path: PathBuf,
    /// The session of an earlier window, after this window has replaced it in the file.
    earlier: Option<LastSession>,
    is_replaced: bool,
}

impl SessionFile {
    pub fn new(data: &Path) -> Self {
        Self { path: data.join("last-session.json"), earlier: None, is_replaced: false }
    }

    /// Returns the last session of an earlier window. An unreadable file counts as a missing one.
    pub fn earlier(&self) -> Option<LastSession> {
        if self.is_replaced { self.earlier.clone() } else { self.read() }
    }

    /// Replaces the session in the file with the one of this window.
    pub fn store(&mut self, session: &LastSession) -> io::Result<()> {
        if !self.is_replaced {
            (self.earlier, self.is_replaced) = (self.read(), true);
        }
        let folder = self.path.parent().unwrap_or(Path::new(""));
        fs::create_dir_all(folder)?;
        // Only the user can read the new file.
        let mut new = tempfile::Builder::new().prefix(".new-").tempfile_in(folder)?;
        new.write_all(&serde_json::to_vec(session)?)?;
        new.persist(&self.path).map_err(|error| error.error)?;
        Ok(())
    }

    fn read(&self) -> Option<LastSession> {
        serde_json::from_slice(&fs::read(&self.path).ok()?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(path: &str) -> LastSession {
        let start = Place { line: 0, column: 0 };
        let sight = StoredSight { cursor: start, start, item: None };
        LastSession { files: vec![StoredFile { path: path.into(), sight }], panes: None }
    }

    #[test]
    fn a_window_keeps_the_session_that_it_replaces() {
        let data = tempfile::tempdir().unwrap();
        let folder = data.path().join("new");
        let mut first = SessionFile::new(&folder);
        assert_eq!(first.earlier(), None);
        first.store(&session("/a.rs")).unwrap();
        assert_eq!(first.earlier(), None);

        let mut second = SessionFile::new(&folder);
        // The first window still runs, and its last change counts.
        first.store(&session("/b.rs")).unwrap();
        assert_eq!(second.earlier(), Some(session("/b.rs")));
        second.store(&session("/c.rs")).unwrap();
        second.store(&session("/d.rs")).unwrap();
        assert_eq!(second.earlier(), Some(session("/b.rs")));
        assert_eq!(SessionFile::new(&folder).earlier(), Some(session("/d.rs")));
    }

    #[test]
    fn a_damaged_file_is_not_a_session() {
        let data = tempfile::tempdir().unwrap();
        fs::write(data.path().join("last-session.json"), "{\"files\": [").unwrap();
        assert_eq!(SessionFile::new(data.path()).earlier(), None);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_the_session() {
        use std::os::unix::fs::PermissionsExt;

        let data = tempfile::tempdir().unwrap();
        SessionFile::new(data.path()).store(&session("/a.rs")).unwrap();
        let file = fs::metadata(data.path().join("last-session.json")).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }
}
