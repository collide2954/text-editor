//! Tests of the client with a server that the tests play.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod bouncer;
mod channels;
mod commands;
mod connection;
mod messages;
mod registration;
mod robust;
mod stored;
mod world;
