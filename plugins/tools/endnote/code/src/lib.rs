//! The references of an [EndNote](https://endnote.com) library for the editor.
//!
//! This crate only reads the library, and it does not need EndNote. It gets the files from [`Files`],
//! because the plugin is a WebAssembly component without a file system.

pub mod bib;
pub mod check;
pub mod citation;
pub mod collection;
pub mod header;
pub mod key;
pub mod library;
mod plugin;
pub mod sqlite;
pub mod work;

pub use plugin::run;

#[cfg(target_os = "wasi")]
text_editor_interface::plugin!(start);

#[cfg(target_os = "wasi")]
fn start() -> std::io::Result<()> {
    text_editor_interface::run(run)
}

/// The files outside this crate.
pub trait Files {
    /// Returns the content of a file from a position, up to a length. It is shorter at the end of the
    /// file, and empty after it. The error is for the user.
    fn part(
        &self,
        path: &str,
        start: u64,
        length: u32,
    ) -> impl Future<Output = Result<Vec<u8>, String>>;

    /// Returns the names of the files and folders in a folder.
    fn names(&self, folder: &str) -> impl Future<Output = Result<Vec<String>, String>>;
}
