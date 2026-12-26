//! Tests with real servers and bouncers on this computer. They run only on request, because they
//! need the programs `ngircd`, `ergo`, `soju` and `znc`.
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod bouncers;
mod host;
mod programs;
mod servers;
