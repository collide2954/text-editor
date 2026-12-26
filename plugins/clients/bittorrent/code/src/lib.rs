//! The plugin for torrents. The client is a state machine without sockets, files and a clock, so that
//! its tests need none of them.

mod address;
mod announce;
mod bits;
mod client;
mod editor;
mod engine;
mod hash;
mod http;
mod layout;
mod limit;
mod magnet;
mod metainfo;
mod peer;
mod picker;
mod plugin;
mod real;
mod saved;
mod shared;
mod surroundings;
mod swarm;
mod table;
mod torrent;
pub mod tracker;
mod upload;
mod views;
pub mod wire;

pub use address::Filter;
pub use client::{Addition, Client};
pub use engine::Engine;
pub use hash::{BLOCK, InfoHash};
pub use layout::Part;
pub use magnet::Magnet;
pub use metainfo::{File, Info, LARGEST_TORRENT, Metainfo};
pub use picker::Key;
pub use plugin::{run, serve};
pub use real::Sockets;
pub use shared::{Action, Opened, Place, Report, Settings};
pub use surroundings::{Disk, Keep, Net};
pub use torrent::{Options, Phase, Torrent};

#[cfg(target_os = "wasi")]
text_editor_interface::plugin!(start);

#[cfg(target_os = "wasi")]
fn start() -> std::io::Result<()> {
    text_editor_interface::run(run)
}
