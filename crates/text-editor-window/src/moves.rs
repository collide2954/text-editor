use text_editor_protocol::FileId;

use crate::panes::PaneId;

/// The animations of a frame. Each number identifies an animation, and a newer animation has a
/// larger number. A key press or a click ends all earlier animations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moves {
    /// The text scrolls smoothly from its previous position.
    pub text: Option<u64>,
    /// The pane below the file slides open or closed.
    pub pane: Option<u64>,
    /// The completions at the cursor or in a prompt fade in.
    pub list: Option<u64>,
    /// The light of the minibuffer appears, because a question waits.
    pub glow: Option<u64>,
    /// The line of the cursor lights up after a jump to another place, and fades.
    pub pulse: Option<u64>,
}

/// The state of a frame that is compared with the next frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct Still {
    pub file: Option<FileId>,
    pub pane: PaneId,
    /// Whether there is a pane below all files, which slides open and closed.
    pub has_pane: bool,
    /// Whether there are completions at the cursor, and in a prompt.
    pub has_lists: [bool; 2],
    pub has_question: bool,
}

/// Compares each frame with the previous one to start the animations.
#[derive(Debug, Default)]
pub struct Tracker {
    pub is_on: bool,
    moves: Moves,
    glides: bool,
    pulses: bool,
    last: Option<Still>,
    count: u64,
}

impl Tracker {
    pub fn stop(&mut self) {
        self.moves = Moves::default();
        (self.glides, self.pulses) = (false, false);
    }

    /// Animates the scroll position of the text in the next frame.
    pub const fn glide(&mut self) {
        self.glides = true;
    }

    /// Lights up the line of the cursor in the next frame.
    pub const fn pulse(&mut self) {
        self.pulses = true;
    }

    pub fn compare(&mut self, new: Still) -> Moves {
        let glides = std::mem::take(&mut self.glides);
        let pulses = std::mem::take(&mut self.pulses);
        let Some(old) = self.last.replace(new).filter(|_| self.is_on) else {
            self.moves = Moves::default();
            return self.moves;
        };
        self.count += 1;
        let number = Some(self.count);
        if pulses {
            self.moves.pulse = number;
        }
        let slides = old.has_pane != new.has_pane;
        if slides {
            self.moves.pane = number;
        }
        // A pane that opens or closes can shift the text, and then both are animated together.
        if (old.file, old.pane) != (new.file, new.pane) {
            self.moves.text = None;
        } else if glides || slides {
            self.moves.text = number;
        }
        if new.has_lists.iter().zip(old.has_lists).any(|(new, old)| *new && !old) {
            self.moves.list = number;
        }
        if new.has_question && !old.has_question {
            self.moves.glow = number;
        }
        self.moves
    }
}
