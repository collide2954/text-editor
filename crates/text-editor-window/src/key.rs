use std::fmt;
use std::str::FromStr;

use text_editor_plugin::keys::CHARACTER;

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
    /// Any typed character, in the key table of a plugin.
    Any,
}

const NAMES: [(&str, Name); 15] = [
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
    (CHARACTER, Name::Any),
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
    pub const ANY: Self = Self { control: false, alt: false, shift: false, name: Name::Any };

    pub const fn character(character: char) -> Self {
        Self { control: false, alt: false, shift: false, name: Name::Character(character) }
    }

    /// Returns the characters that a terminal sends for this key. `application_arrows` is the
    /// application cursor mode, which has other codes for the arrow keys, Home and End.
    pub fn code(self, application_arrows: bool) -> String {
        let held = 1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.control);
        let letter = |letter| match (held, application_arrows) {
            (1, true) => format!("\u{1b}O{letter}"),
            (1, false) => format!("\u{1b}[{letter}"),
            _ => format!("\u{1b}[1;{held}{letter}"),
        };
        let number = |number| match held {
            1 => format!("\u{1b}[{number}~"),
            _ => format!("\u{1b}[{number};{held}~"),
        };
        let code = match self.name {
            Name::Up => return letter('A'),
            Name::Down => return letter('B'),
            Name::Right => return letter('C'),
            Name::Left => return letter('D'),
            Name::Home => return letter('H'),
            Name::End => return letter('F'),
            Name::Delete => return number(3),
            Name::PageUp => return number(5),
            Name::PageDown => return number(6),
            Name::Tab if self.shift => return "\u{1b}[Z".into(),
            Name::Any => return String::new(),
            Name::Enter => '\r',
            Name::Tab => '\t',
            Name::Escape => '\u{1b}',
            Name::Backspace => '\u{7f}',
            Name::Character(character) if self.control => match character {
                ' ' | '@' => '\0',
                '/' => '\u{1f}',
                '?' => '\u{7f}',
                'a'..='z' | '['..='_' => char::from(character as u8 & 0x1f),
                _ => character,
            },
            Name::Character(character) => character,
        };
        if self.alt { format!("\u{1b}{code}") } else { code.into() }
    }

    /// Whether the key of a sequence matches a pressed one.
    pub fn stands_for(self, pressed: Self) -> bool {
        self == pressed || self == Self::ANY && pressed.typed().is_some()
    }

    /// Returns the character that the key inserts. A key with Ctrl or Alt does not insert one.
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
