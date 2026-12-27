//! Writes of whole files.
//!
//! The new content usually goes to a temporary file in the same folder, which then replaces the old file
//! with a rename. A crash leaves either the old or the new content. If the file would lose another name or
//! its owner, or if a rename is not possible there, the content goes into the old file itself.

use std::fs::{self, Metadata};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::Path;

use tempfile::{Builder, NamedTempFile, PersistError};

use crate::disk::Stamp;

/// The start of the name of a temporary file.
const PREFIX: &str = ".text-editor-";

/// Writes a file, and returns its new stamp.
pub fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<Stamp> {
    let old = fs::metadata(path).ok();
    if old.as_ref().is_some_and(has_other_names) {
        return write_in_place(path, bytes);
    }
    let is_there = old.is_some();
    let without_rename = |error: io::Error| {
        if is_there && is_about_place(&error) { write_in_place(path, bytes) } else { Err(error) }
    };
    match write_beside(path, old.as_ref(), bytes) {
        Ok(Some(new)) => {
            let stamp = Stamp::of(&new.as_file().metadata()?);
            match new.persist(path) {
                Ok(file) => Ok(stamp.renamed(&file.metadata()?)),
                Err(PersistError { error, file }) => {
                    drop(file);
                    without_rename(error)
                }
            }
        }
        Ok(None) => write_in_place(path, bytes),
        Err(error) => without_rename(error),
    }
}

/// Writes a new file with a temporary file, and fails with `AlreadyExists` instead of replacing a file.
pub fn write_new(path: &Path, bytes: &[u8]) -> io::Result<Stamp> {
    let new = write_beside(path, None, bytes)?.ok_or(ErrorKind::PermissionDenied)?;
    let stamp = Stamp::of(&new.as_file().metadata()?);
    let file = match new.persist_noclobber(path) {
        // Not every file system supports a rename that never replaces a file.
        Err(PersistError { error, file }) if error.kind() != ErrorKind::AlreadyExists => {
            if path.try_exists()? {
                return Err(ErrorKind::AlreadyExists.into());
            }
            file.persist(path)
        }
        result => result,
    };
    Ok(stamp.renamed(&file.map_err(|error| error.error)?.metadata()?))
}

/// Whether the file has several hard links. A rename would change only one of them.
#[cfg(unix)]
fn has_other_names(file: &Metadata) -> bool {
    std::os::unix::fs::MetadataExt::nlink(file) > 1
}

#[cfg(not(unix))]
const fn has_other_names(_: &Metadata) -> bool {
    false
}

/// Whether an error is about the place of a file and not about its content. The folder can be read-only,
/// or the file can be a mount point, as in a container.
fn is_about_place(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::PermissionDenied
            | ErrorKind::ReadOnlyFilesystem
            | ErrorKind::ResourceBusy
            | ErrorKind::CrossesDevices
    )
}

/// Writes the content into the file itself. If the disk is full, the old content stays.
fn write_in_place(path: &Path, bytes: &[u8]) -> io::Result<Stamp> {
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path)?;
    let mut old = Vec::new();
    file.read_to_end(&mut old)?;
    if let Err(error) = replace(&mut file, bytes, old.len()) {
        let _ = replace(&mut file, &old, old.len());
        return Err(error);
    }
    Ok(Stamp::of(&file.metadata()?))
}

/// Replaces the content of a file with the length `old`. The part after the old end comes first, because
/// only this part needs more space.
fn replace(file: &mut fs::File, bytes: &[u8], old: usize) -> io::Result<()> {
    let (start, rest) = bytes.split_at(old.min(bytes.len()));
    file.seek(SeekFrom::Start(start.len() as u64))?;
    file.write_all(rest)?;
    file.rewind()?;
    file.write_all(start)?;
    file.set_len(bytes.len() as u64)?;
    file.sync_all()
}

/// Writes a temporary file with the content and the properties that `path`
/// gets. Returns `None` if the system does not allow the owner.
fn write_beside(
    path: &Path,
    old: Option<&Metadata>,
    bytes: &[u8],
) -> io::Result<Option<NamedTempFile>> {
    let folder = path.parent().ok_or(ErrorKind::InvalidInput)?;
    #[cfg(target_os = "linux")]
    if let Some(file) = without_name(folder) {
        if !fill(&file, path, old, bytes)? {
            return Ok(None);
        }
        if let Ok(new) = named(file, folder) {
            return Ok(Some(new));
        }
    }
    let mut new = Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        new.permissions(fs::Permissions::from_mode(0o666));
    }
    let new = new.prefix(PREFIX).tempfile_in(folder)?;
    Ok(fill(new.as_file(), path, old, bytes)?.then_some(new))
}

/// Creates a file without a name, which the system deletes if the host ends. Not every file system
/// supports it.
#[cfg(target_os = "linux")]
fn without_name(folder: &Path) -> Option<fs::File> {
    use rustix::fs::{Mode, OFlags, open};
    let flags = OFlags::TMPFILE | OFlags::RDWR | OFlags::CLOEXEC;
    open(folder, flags, Mode::from_raw_mode(0o666)).ok().map(fs::File::from)
}

/// Links a file without a name into the folder, because only a file with a name can replace another one.
#[cfg(target_os = "linux")]
fn named(file: fs::File, folder: &Path) -> io::Result<NamedTempFile> {
    use std::os::fd::AsRawFd;

    use rustix::fs::{AtFlags, CWD, linkat};
    let own = format!("/proc/self/fd/{}", file.as_raw_fd());
    let link = |path: &Path| Ok(linkat(CWD, &own, CWD, path, AtFlags::SYMLINK_FOLLOW)?);
    let ((), path) = Builder::new().prefix(PREFIX).make_in(folder, link)?.into_parts();
    Ok(NamedTempFile::from_parts(file, path))
}

/// Writes the content and the properties of the old file at `path` to a new one. Returns `false` if the
/// system does not allow the owner or the group.
#[cfg_attr(
    not(target_os = "linux"),
    expect(unused_variables, reason = "only Linux copies attributes")
)]
fn fill(mut new: &fs::File, path: &Path, old: Option<&Metadata>, bytes: &[u8]) -> io::Result<bool> {
    #[cfg(unix)]
    if let Some(old) = old
        && !set_owner(new, old)?
    {
        return Ok(false);
    }
    new.write_all(bytes)?;
    if let Some(old) = old {
        // A change of the group can clear permission bits, so the permissions are set after it.
        new.set_permissions(old.permissions())?;
        #[cfg(target_os = "linux")]
        copy_attributes(path, new);
    }
    new.sync_all()?;
    Ok(true)
}

/// Sets the owner and the group of the old file on a new one. Returns whether it has them.
#[cfg(unix)]
fn set_owner(new: &fs::File, old: &Metadata) -> io::Result<bool> {
    use std::os::unix::fs::{MetadataExt, fchown};
    let is_same = |own: &Metadata| own.uid() == old.uid() && own.gid() == old.gid();
    let own = new.metadata()?;
    if is_same(&own) {
        return Ok(true);
    }
    // Only an administrator can change the owner.
    let owner = (own.uid() != old.uid()).then(|| old.uid());
    let _ = fchown(new, owner, Some(old.gid()));
    Ok(is_same(&new.metadata()?))
}

/// Copies the extended attributes of the old file, such as access control lists, as far as the
/// system allows it.
#[cfg(target_os = "linux")]
fn copy_attributes(old: &Path, new: &fs::File) {
    use rustix::fs::{XattrFlags, fsetxattr, getxattr, listxattr};
    // Linux limits the list of names and each value to 64 KiB.
    let (mut names, mut value) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    let length = listxattr(old, &mut names[..]).unwrap_or_default();
    for name in names[..length].split(|byte| *byte == 0).filter(|name| !name.is_empty()) {
        if let Ok(length) = getxattr(old, name, &mut value[..]) {
            let _ = fsetxattr(new, name, &value[..length], XattrFlags::empty());
        }
    }
}
