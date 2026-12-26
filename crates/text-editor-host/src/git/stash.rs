//! The stash, which keeps changes beside the commits.

use text_editor_protocol::Problem;

use super::act;
use super::look::Look;

/// Moves all changes in tracked files into the stash. Returns `false` if there was nothing to move.
pub fn save(look: &Look, message: &str) -> Result<bool, Problem> {
    let last = || look.git(&["rev-parse", "--verify", "--quiet", "refs/stash"]).ok();
    let before = last();
    act(look, "Not stashed", &["stash", "push", "--quiet", "--message", message])?;
    Ok(last() != before)
}

/// Moves the last changes in the stash back into the files and the index.
pub fn pop(look: &Look) -> Result<(), Problem> {
    act(look, "Your changes stay in the stash", &["stash", "pop", "--quiet", "--index"])
}
