//! Named positions in the files, and the positions before the jumps.

use super::Editor;

/// The name of the position before the last jump in a file.
pub(super) const LAST_JUMP: char = '\'';

impl Editor {
    /// Names a position in the file. An uppercase letter names only one position in all
    /// files.
    pub(super) fn name_position(&mut self, name: char, position: usize) {
        if name.is_uppercase() {
            for file in &mut self.files {
                file.names.remove(&name);
            }
        }
        self.file_mut().names.insert(name, position);
    }

    /// Returns the position with a name, and the index of its file.
    pub(super) fn named_position(&self, name: char) -> Option<(usize, usize)> {
        let find = |index: usize| Some((index, *self.files[index].names.get(&name)?));
        find(self.current)
            .or_else(|| name.is_uppercase().then(|| (0..self.files.len()).find_map(find)).flatten())
    }

    /// Saves a position in the file for `go-back`, because the cursor jumps away from it.
    pub(super) fn note_jump(&mut self, position: usize) {
        self.back.extend(self.file().id().map(|file| (file, position)));
        self.forward.clear();
        self.name_position(LAST_JUMP, position);
    }

    /// Jumps back to the position before the last jump, or forward again.
    pub(super) fn go_along(&mut self, is_back: bool) {
        let cursor = self.file().cursor();
        let here = self.file().id().map(|file| (file, cursor));
        let (from, to) = if is_back {
            (&mut self.back, &mut self.forward)
        } else {
            (&mut self.forward, &mut self.back)
        };
        // The positions in a closed file are lost.
        let index = |file| self.files.iter().position(|own| own.id() == Some(file));
        let mut found = std::iter::from_fn(|| from.pop());
        let Some((index, position)) = found.find_map(|(file, at)| Some((index(file)?, at))) else {
            let place =
                if is_back { "earlier position to go back" } else { "later position to go" };
            self.message = format!("No {place} to");
            return;
        };
        to.extend(here);
        self.name_position(LAST_JUMP, cursor);
        self.go_to(index, position);
    }
}
