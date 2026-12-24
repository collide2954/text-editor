use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Name {
    Character(char),
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

const NAMES: [(&str, Name); 14] = [
    ("SPC", Name::Character(' ')),
    ("RET", Name::Enter),
    ("TAB", Name::Tab),
    ("ESC", Name::Escape),
    ("DEL", Name::Backspace),
    ("delete", Name::Delete),
    ("up", Name::Up),
    ("down", Name::Down),
    ("left", Name::Left),
    ("right", Name::Right),
    ("home", Name::Home),
    ("end", Name::End),
    ("prior", Name::PageUp),
    ("next", Name::PageDown),
];

/// A key with its modifiers, written as in Emacs: `C-` is Ctrl, `M-` is Alt and `S-` is Shift.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub name: Name,
}

impl Key {
    pub const fn character(character: char) -> Self {
        Self { control: false, alt: false, shift: false, name: Name::Character(character) }
    }

    /// The character that the key types, if it types one.
    pub const fn typed(self) -> Option<char> {
        match self.name {
            Name::Character(character) if !self.control && !self.alt => Some(character),
            _ => None,
        }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, sign) in [(self.control, "C-"), (self.alt, "M-"), (self.shift, "S-")] {
            if held {
                f.write_str(sign)?;
            }
        }
        match (NAMES.iter().find(|(_, name)| *name == self.name), self.name) {
            (Some((name, _)), _) => f.write_str(name),
            (None, Name::Character(character)) => write!(f, "{character}"),
            (None, _) => Ok(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownKey(pub String);

impl fmt::Display for UnknownKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} is not a key", self.0)
    }
}

impl std::error::Error for UnknownKey {}

impl FromStr for Key {
    type Err = UnknownKey;

    fn from_str(text: &str) -> Result<Self, UnknownKey> {
        let mut key = Self::character(' ');
        let mut rest = text;
        loop {
            let (held, after) = match rest.get(..2) {
                Some("C-") => (&mut key.control, &rest[2..]),
                Some("M-") => (&mut key.alt, &rest[2..]),
                Some("S-") => (&mut key.shift, &rest[2..]),
                _ => break,
            };
            if after.is_empty() {
                break;
            }
            *held = true;
            rest = after;
        }
        let mut characters = rest.chars();
        key.name = if let (Some(character), None) = (characters.next(), characters.next()) {
            Name::Character(character)
        } else {
            let named = NAMES.iter().find(|(name, _)| *name == rest);
            named.ok_or_else(|| UnknownKey(text.to_owned()))?.1
        };
        Ok(key)
    }
}
