//! The which-key plugin, named after the one in Emacs. After a short pause in a key sequence such as
//! `C-x`, it lists the keys that can follow.

mod list;
mod plugin;

pub use list::{Style, pages};
pub use plugin::{PAUSE, run};

#[cfg(target_os = "wasi")]
text_editor_interface::plugin!(start);

#[cfg(target_os = "wasi")]
fn start() -> std::io::Result<()> {
    text_editor_interface::run(run)
}
