//! What a plugin is, and the package that brings it.

mod manifest;
mod package;

use std::path::PathBuf;
use std::{env, io};

pub use manifest::{
    GrammarFiles, Head, INTERFACE, Interpreter, Manifest, ServerProgram, Task, is_id,
};
pub use package::{LONGEST_PACKAGE, Package, file_name, hex, pack, pack_folder, sha256, unhex};
pub use semver::Version;

/// The folder where the editor and its host keep their data. Tests keep theirs away from that of
/// the user.
pub fn data_folder() -> io::Result<PathBuf> {
    match env::var_os("TEXT_EDITOR_DATA") {
        Some(folder) => Ok(folder.into()),
        None => {
            Ok(env::home_dir().ok_or(io::ErrorKind::NotFound)?.join(".local/share/text-editor"))
        }
    }
}
