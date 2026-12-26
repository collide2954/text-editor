//! The plugin manifest and the package format.

mod button;
mod code;
mod interpreter;
pub mod keys;
mod manifest;
mod mode_line;
mod package;
mod theme;

use std::path::PathBuf;
use std::{env, io};

pub use button::{LineButton, LinePattern};
pub use code::{CodeCommand, CodeFile, EDITS, GUIDE, Right, help};
pub use interpreter::{Interpreter, PositionFormat};
pub use keys::KeysFile;
pub use manifest::{
    Feature, GrammarFiles, Head, INTERFACE, Manifest, Rules, ServerProgram, TagSyntax,
    TestCommands, is_id,
};
pub use mode_line::{ModeBar, ModeField, ModeFill, ModeItem, ModeLineFile, ModeSpace, ModeTone};
pub use package::{
    LONGEST_PACKAGE, Package, SOURCE, file_name, files_in, hex, pack, pack_code, pack_folder,
    plugin_folder, plugin_folders, sha256, unhex,
};
pub use semver::Version;
pub use theme::{Rgb, ThemeColors, ThemeEdge, ThemeFile, ThemeSpace};

/// Returns the data folder of the editor and its host. Tests set `TEXT_EDITOR_DATA` to keep their
/// data separate from that of the user.
pub fn data_folder() -> io::Result<PathBuf> {
    folder("TEXT_EDITOR_DATA", ".local/share/text-editor")
}

/// Returns the folder of the settings, which contains nothing private. Tests set
/// `TEXT_EDITOR_SETTINGS`.
pub fn settings_folder() -> io::Result<PathBuf> {
    folder("TEXT_EDITOR_SETTINGS", ".config/text-editor")
}

fn folder(variable: &str, in_home: &str) -> io::Result<PathBuf> {
    match env::var_os(variable) {
        Some(folder) => Ok(folder.into()),
        None => Ok(env::home_dir().ok_or(io::ErrorKind::NotFound)?.join(in_home)),
    }
}
