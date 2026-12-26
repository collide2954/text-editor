use std::collections::HashMap;

use text_editor_text::{Piece, Shape};

use crate::editor::{Editor, Effect};

/// The name of the register that belongs to the clipboard.
pub(in crate::editor) const CLIPBOARD: char = '"';
/// The names of the registers for the last deleted lines, with the latest first.
const DELETED: std::ops::RangeInclusive<char> = '1'..='9';

/// The origin of the content of a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Copied,
    Deleted,
}

/// Named places for text beside the clipboard. The clipboard is a register too, so that its text
/// keeps its shape.
#[derive(Debug, Default)]
pub struct Registers {
    pieces: HashMap<char, Piece>,
    /// Whether the clipboard still has the content of its register. Another program can change it while
    /// the window has no focus, and the editor cannot see that.
    pub is_current: bool,
}

impl Registers {
    pub fn get(&self, name: char) -> Option<&Piece> {
        self.pieces.get(&own_name(name).to_ascii_lowercase())
    }

    pub fn set(&mut self, name: char, piece: Piece) {
        self.pieces.insert(own_name(name), piece);
    }

    /// Stores a piece. Without a name, it goes to the clipboard, and also to the register of the last
    /// copy or of the last deletions. Returns whether the clipboard changes.
    pub fn keep(&mut self, name: Option<char>, piece: &Piece, origin: Origin) -> bool {
        match name.map(own_name) {
            Some('_') => return false,
            Some(name) if name.is_uppercase() => {
                let name = name.to_ascii_lowercase();
                self.pieces.entry(name).or_default().add(piece);
                return false;
            }
            Some(name) if name != CLIPBOARD => {
                self.set(name, piece.clone());
                return false;
            }
            _ => {}
        }
        let is_small = piece.shape != Shape::Lines && !piece.text.contains('\n');
        match origin {
            Origin::Copied => self.set('0', piece.clone()),
            Origin::Deleted if is_small => self.set('-', piece.clone()),
            Origin::Deleted => {
                let mut next = piece.clone();
                for name in DELETED {
                    match self.pieces.insert(name, next) {
                        Some(old) => next = old,
                        None => break,
                    }
                }
            }
        }
        self.set(CLIPBOARD, piece.clone());
        self.is_current = true;
        true
    }

    /// Updates the register of the clipboard. The same content keeps its shape.
    pub fn note(&mut self, text: &str) {
        if self.get(CLIPBOARD).is_none_or(|piece| piece.text != text) {
            self.set(CLIPBOARD, Piece::new(text.to_owned()));
        }
        self.is_current = true;
    }
}

/// Returns the name of a register, where the clipboard and the primary selection are the same.
const fn own_name(name: char) -> char {
    if matches!(name, '+' | '*') { CLIPBOARD } else { name }
}

impl Editor {
    /// Updates the register of the clipboard after commands that copy.
    pub(in crate::editor) fn note_copies(&mut self, effects: &[Effect]) {
        for effect in effects {
            if let Effect::Copy(text) = effect {
                self.registers.note(text);
            }
        }
    }
}
