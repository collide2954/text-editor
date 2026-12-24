use text_editor_protocol::FileId;

/// What moves on the way to a screen. Each movement has a number of its own, and larger ones are
/// newer. A key or a click ends all that moved before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moves {
    /// The text glides from the place where it was.
    pub text: Option<u64>,
    /// The pane below the file slides open or closed.
    pub pane: Option<u64>,
    /// The names that can go on, or the choices of a prompt, fade in.
    pub list: Option<u64>,
}

/// The parts of a screen that can move to the next one.
#[derive(Clone, Copy, Debug, Default)]
pub struct Still {
    pub file: Option<FileId>,
    pub has_pane: bool,
    pub has_names: bool,
    pub has_choices: bool,
}

/// Compares each screen with the one before.
#[derive(Debug, Default)]
pub struct Tracker {
    pub is_on: bool,
    moves: Moves,
    glides: bool,
    last: Option<Still>,
    count: u64,
}

impl Tracker {
    pub fn stop(&mut self) {
        self.moves = Moves::default();
        self.glides = false;
    }

    /// Lets the text glide to its place on the next screen.
    pub const fn glide(&mut self) {
        self.glides = true;
    }

    pub fn compare(&mut self, new: Still) -> Moves {
        let glides = std::mem::take(&mut self.glides);
        let Some(old) = self.last.replace(new).filter(|_| self.is_on) else {
            self.moves = Moves::default();
            return self.moves;
        };
        self.count += 1;
        let number = Some(self.count);
        let slides = old.has_pane != new.has_pane;
        if slides {
            self.moves.pane = number;
        }
        // A pane that opens can push the text, and then both move together.
        if old.file != new.file {
            self.moves.text = None;
        } else if glides || slides {
            self.moves.text = number;
        }
        if new.has_names && !old.has_names || new.has_choices && !old.has_choices {
            self.moves.list = number;
        }
        self.moves
    }
}
