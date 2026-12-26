//! A program in the place of Python, which plays a kernel for `host.rs`. It is a test without a
//! harness, because a host starts it with the arguments of Python. Without a host, it does nothing.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

#[path = "shared/made_up.rs"]
mod made_up;

fn main() {
    made_up::play();
}
