//! The plugin manifest and the package format.

mod manifest;
mod package;

use std::path::PathBuf;
use std::{env, io};

pub use manifest::{GrammarFiles, Head, INTERFACE, Manifest, ServerProgram, TestCommands, is_id};
pub use package::{LONGEST_PACKAGE, Package, file_name, hex, pack, pack_folder, sha256, unhex};
pub use semver::Version;

/// Returns the data folder of the editor and its host. Tests set `TEXT_EDITOR_DATA` to keep their
/// data separate from that of the user.
pub fn data_folder() -> io::Result<PathBuf> {
    match env::var_os("TEXT_EDITOR_DATA") {
        Some(folder) => Ok(folder.into()),
        None => {
            Ok(env::home_dir().ok_or(io::ErrorKind::NotFound)?.join(".local/share/text-editor"))
        }
    }
}
