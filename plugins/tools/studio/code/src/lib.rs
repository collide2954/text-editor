//! The Studio plugin. It runs the Python cells of a file, and shows their results below them.

mod album;
pub mod cells;
mod comparison;
mod contents;
mod desk;
mod job;
pub mod kernel;
mod layout;
mod offer;
mod panes;
mod plugin;
mod render;
mod sheets;

pub use plugin::run;

#[cfg(target_os = "wasi")]
text_editor_interface::plugin!(start);

#[cfg(target_os = "wasi")]
fn start() -> std::io::Result<()> {
    text_editor_interface::run(run)
}
