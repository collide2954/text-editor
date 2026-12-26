//! A folder of a plugin in the downloads folder.

use std::fmt;
use std::rc::Rc;

use crate::calls::WRONG;
use crate::{Call, Calls, FileId, OpenedFolder, Outcome, PlannedFile};

/// A folder in the downloads folder. The editor closes it when this is dropped. The files are known by
/// their place in the list of [`Folder::open`].
pub struct Folder {
    calls: Rc<Calls>,
    opened: OpenedFolder,
    is_open: bool,
}

impl Folder {
    /// Creates a folder, or opens one that has the name of an earlier [`Folder`].
    pub async fn open(
        calls: Rc<Calls>,
        name: String,
        files: Vec<PlannedFile>,
        is_known: bool,
    ) -> Result<Self, String> {
        let count = files.len();
        match calls.call(Call::OpenFolder { name, files, is_known }).await? {
            Outcome::Folder(opened) if opened.files.len() == count => {
                Ok(Self { calls, opened, is_open: true })
            }
            _ => Err(WRONG.into()),
        }
    }

    /// Returns the folder at the time of [`Folder::open`].
    pub const fn opened(&self) -> &OpenedFolder {
        &self.opened
    }

    fn file(&self, index: usize) -> Result<FileId, String> {
        self.opened.files.get(index).map(|file| file.file).ok_or_else(|| WRONG.into())
    }

    /// Reads a part of a file, which is shorter at its end.
    pub async fn read(&self, index: usize, start: u64, length: u32) -> Result<Vec<u8>, String> {
        let file = self.file(index)?;
        match self.calls.call(Call::Read { file, start, length }).await? {
            Outcome::Content(content) => Ok(content),
            _ => Err(WRONG.into()),
        }
    }

    pub async fn write(&self, index: usize, start: u64, content: Vec<u8>) -> Result<(), String> {
        let file = self.file(index)?;
        self.calls.call(Call::Write { file, start, content }).await.map(drop)
    }

    /// Completes a file under its final name, and returns its path for a message.
    pub async fn finish(&self, index: usize) -> Result<String, String> {
        let file = self.file(index)?;
        match self.calls.call(Call::Finish { file, is_complete: true }).await? {
            Outcome::Finished { path } => Ok(path),
            _ => Err(WRONG.into()),
        }
    }

    /// Waits until the disk has everything.
    pub async fn sync(&self) -> Result<(), String> {
        self.calls.call(Call::Sync { folder: self.opened.folder }).await.map(drop)
    }

    /// Deletes the files that the plugin has created.
    pub async fn delete(mut self) -> Result<(), String> {
        self.is_open = false;
        self.calls.call(Call::DeleteFolder { folder: self.opened.folder }).await.map(drop)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if self.is_open {
            self.calls.send(Call::CloseFolder { folder: self.opened.folder });
        }
    }
}

impl fmt::Debug for Folder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.opened.fmt(f)
    }
}
