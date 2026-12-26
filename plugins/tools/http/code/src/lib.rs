//! The HTTP plugin. It sends the requests in a text file, and shows the responses below them.

mod compose;
mod json;
mod masks;
mod page;
mod plugin;
mod prepare;
mod shown;
pub mod source;
mod variables;

pub use plugin::run;

#[cfg(target_os = "wasi")]
text_editor_interface::plugin!(start);

#[cfg(target_os = "wasi")]
fn start() -> std::io::Result<()> {
    text_editor_interface::run(run)
}
