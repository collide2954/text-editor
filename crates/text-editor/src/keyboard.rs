use iced::keyboard::key::{Named, Physical};
use iced::keyboard::{Key as Pressed, Modifiers};
use text_editor_window::{Key, Name};

/// Converts a key press to the keys of the editor. One key press can type several characters.
pub fn keys(
    key: &Pressed,
    modified: &Pressed,
    physical: Physical,
    modifiers: Modifiers,
    text: Option<&str>,
) -> Vec<Key> {
    let (control, alt) = (modifiers.control(), modifiers.alt());
    let typed = text.filter(|text| !text.is_empty() && !text.contains(char::is_control));
    // AltGr is reported as Ctrl+Alt, so a key types text with both modifiers or with neither.
    if let Some(text) = typed.filter(|_| control == alt) {
        return text.chars().map(Key::character).collect();
    }
    // In a compose sequence, only the last key has text. The keys before it are ignored.
    let is_sign = !matches!(key, Pressed::Named(named) if *named != Named::Space);
    if is_sign && text.is_none() && !control && !alt {
        return Vec::new();
    }
    let (name, shift) = if let Pressed::Named(named) = key {
        let Some(name) = name(*named) else { return Vec::new() };
        (name, modifiers.shift())
    } else {
        // Shift is part of a symbol such as `<`, but a separate modifier for a letter.
        let sign = match modified {
            Pressed::Character(text) => text.chars().next(),
            _ => None,
        };
        let letter = key.to_latin(physical).filter(char::is_ascii_alphabetic);
        match (letter, sign) {
            (Some(letter), _) => (Name::Character(letter), modifiers.shift()),
            (None, Some(sign)) => (Name::Character(sign), false),
            (None, None) => return Vec::new(),
        }
    };
    vec![Key { control, alt, shift, name }]
}

const fn name(named: Named) -> Option<Name> {
    Some(match named {
        Named::Space => Name::Character(' '),
        Named::Enter => Name::Enter,
        Named::Tab => Name::Tab,
        Named::Escape => Name::Escape,
        Named::Backspace => Name::Backspace,
        Named::Delete => Name::Delete,
        Named::ArrowUp => Name::Up,
        Named::ArrowDown => Name::Down,
        Named::ArrowLeft => Name::Left,
        Named::ArrowRight => Name::Right,
        Named::Home => Name::Home,
        Named::End => Name::End,
        Named::PageUp => Name::PageUp,
        Named::PageDown => Name::PageDown,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use iced::keyboard::key::Code;

    use super::*;

    fn press(key: &str, modified: &str, code: Code, held: Modifiers, text: &str) -> String {
        let [key, modified] = [key, modified].map(|key| Pressed::Character(key.into()));
        let keys = keys(&key, &modified, Physical::Code(code), held, Some(text));
        keys.iter().map(Key::to_string).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn letters_are_typed() {
        assert_eq!(press("a", "A", Code::KeyA, Modifiers::SHIFT, "A"), "A");
        assert_eq!(press("q", "@", Code::KeyQ, Modifiers::CTRL | Modifiers::ALT, "@"), "@");
    }

    #[test]
    fn a_compose_sequence_types_only_its_result() {
        let press = |key: &str, text| {
            let key = Pressed::Character(key.into());
            let physical = Physical::Code(Code::KeyE);
            keys(&key, &Pressed::Unidentified, physical, Modifiers::empty(), text)
        };
        assert_eq!(press("'", None), []);
        assert_eq!(press("e", Some("\u{e9}")), [Key::character('\u{e9}')]);
        let space = Pressed::Named(Named::Space);
        let physical = Physical::Code(Code::Space);
        assert_eq!(keys(&space, &space, physical, Modifiers::empty(), None), []);
    }

    #[test]
    fn chords_follow_the_names_of_emacs() {
        let shift = Modifiers::SHIFT;
        assert_eq!(press("x", "x", Code::KeyX, Modifiers::CTRL, "\u{18}"), "C-x");
        assert_eq!(press("z", "Z", Code::KeyZ, Modifiers::CTRL | shift, "\u{1a}"), "C-S-z");
        assert_eq!(press(",", "<", Code::Comma, Modifiers::ALT | shift, "<"), "M-<");
        assert_eq!(press("ч", "ч", Code::KeyX, Modifiers::ALT, "ч"), "M-x");
    }

    #[test]
    fn named_keys_keep_their_shift() {
        let up = Pressed::Named(Named::ArrowUp);
        let physical = Physical::Code(Code::ArrowUp);
        let held = Modifiers::CTRL | Modifiers::SHIFT;
        assert_eq!(keys(&up, &up, physical, held, None), ["C-S-up".parse().unwrap()]);
        let space = Pressed::Named(Named::Space);
        let physical = Physical::Code(Code::Space);
        let set = keys(&space, &space, physical, Modifiers::CTRL, Some(" "));
        assert_eq!(set, ["C-SPC".parse().unwrap()]);
    }
}
