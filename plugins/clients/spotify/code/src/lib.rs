//! The plugin for Spotify. It controls the Spotify app on a device of the user through the
//! [Web API](https://developer.spotify.com/documentation/web-api), and plays nothing itself.
//!
//! Each user has an own app at Spotify. The plugin signs in with its client ID, without a secret of the
//! app. All requests go through the editor, and only while a window shows the player or after a command.

mod account;
mod api;
mod corners;
mod cover;
mod desk;
mod logo;
#[cfg(all(target_os = "wasi", feature = "made-up-server"))]
mod made_up;
mod model;
mod player;
mod redirect;
mod sign_in;
mod uri;
mod view;

pub use api::Servers;
pub use desk::run;
pub use sign_in::{PORT, redirect};

#[cfg(target_os = "wasi")]
text_editor_interface::plugin!(start);

#[cfg(all(target_os = "wasi", feature = "made-up-server"))]
fn start() -> std::io::Result<()> {
    text_editor_interface::run(made_up::run)
}

#[cfg(all(target_os = "wasi", not(feature = "made-up-server")))]
fn start() -> std::io::Result<()> {
    let servers = Servers::official().map_err(std::io::Error::other)?;
    text_editor_interface::run(async |messages, editor| run(servers, messages, editor).await)
}
