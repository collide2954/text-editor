//! The issues, pull requests and CI runs of [GitHub](https://github.com) for the editor.
//!
//! This crate opens no connection and no file. It gets both from the editor, because the plugin is a
//! WebAssembly component. Everything that GitHub returns can be from a stranger, so it reaches the
//! window only as plain text.

mod api;
mod body;
mod log;
mod model;
mod plugin;
mod remote;

pub use log::Log;
pub use plugin::run;
pub use remote::{Repository, branch, remotes};

#[cfg(target_os = "wasi")]
text_editor_interface::plugin!(start);

#[cfg(target_os = "wasi")]
fn start() -> std::io::Result<()> {
    text_editor_interface::run(|messages, editor| {
        run(text_editor_interface::clock::Clock::system(), messages, editor)
    })
}
