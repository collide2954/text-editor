//! The list of reactions in the prompt.

use text_editor_interface::Choice;

use crate::messages::Reaction;

/// The reactions that Telegram offers without Premium, with the names for the search.
const ALL: [(&str, &str); 36] = [
    ("\u{1f44d}", "thumbs up"),
    ("\u{2764}", "heart"),
    ("\u{1f525}", "fire"),
    ("\u{1f601}", "grin"),
    ("\u{1f923}", "laughing"),
    ("\u{1f389}", "party"),
    ("\u{1f44f}", "clapping"),
    ("\u{1f64f}", "folded hands"),
    ("\u{1f44c}", "ok"),
    ("\u{1f44e}", "thumbs down"),
    ("\u{1f914}", "thinking"),
    ("\u{1f622}", "crying"),
    ("\u{1f62d}", "sobbing"),
    ("\u{1f631}", "screaming"),
    ("\u{1f92f}", "exploding head"),
    ("\u{1f60d}", "heart eyes"),
    ("\u{1f970}", "smiling with hearts"),
    ("\u{1f929}", "starry eyes"),
    ("\u{1f60e}", "sunglasses"),
    ("\u{1f440}", "eyes"),
    ("\u{1f91d}", "handshake"),
    ("\u{1fae1}", "salute"),
    ("\u{270d}", "writing"),
    ("\u{1f917}", "hug"),
    ("\u{1f937}", "shrug"),
    ("\u{1f4af}", "hundred"),
    ("\u{26a1}", "lightning"),
    ("\u{1f3c6}", "trophy"),
    ("\u{1f494}", "broken heart"),
    ("\u{1f610}", "neutral"),
    ("\u{1f928}", "raised eyebrow"),
    ("\u{1f971}", "yawning"),
    ("\u{1f634}", "sleeping"),
    ("\u{1f913}", "nerd"),
    ("\u{1f621}", "angry"),
    ("\u{1f4a9}", "poop"),
];

/// Returns the choices for a message. The reaction of the user is the first one.
pub fn choices(present: &[Reaction]) -> Vec<Choice> {
    let is_own = |emoji: &str| present.iter().any(|one| one.is_own && one.emoji == emoji);
    let choice = |(emoji, name): (&str, &str)| Choice {
        name: name.into(),
        detail: emoji.into(),
        help: if is_own(emoji) { "Your reaction. RET removes it".into() } else { String::new() },
    };
    let (own, others): (Vec<_>, Vec<_>) = ALL.into_iter().partition(|(emoji, _)| is_own(emoji));
    own.into_iter().chain(others).map(choice).collect()
}

/// Returns the emoji for the name of a choice.
pub fn emoji(name: &str) -> Option<&'static str> {
    ALL.into_iter().find(|(_, other)| *other == name).map(|(emoji, _)| emoji)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn each_reaction_has_its_own_name() {
        let names: HashSet<_> = ALL.iter().map(|(_, name)| name).collect();
        let emojis: HashSet<_> = ALL.iter().map(|(emoji, _)| emoji).collect();
        assert_eq!((names.len(), emojis.len()), (ALL.len(), ALL.len()));
        assert_eq!(emoji("heart"), Some("\u{2764}"));
        assert_eq!(emoji("nothing"), None);
    }

    #[test]
    fn the_reaction_of_the_user_comes_first() {
        let reaction = |emoji: &str, is_own| Reaction { emoji: emoji.into(), count: 1, is_own };
        let list = choices(&[reaction("\u{1f525}", false), reaction("\u{1f44c}", true)]);
        assert_eq!((list[0].name.as_str(), list[1].name.as_str()), ("ok", "thumbs up"));
        assert!(!list[0].help.is_empty() && list[1..].iter().all(|choice| choice.help.is_empty()));
        assert_eq!(list.len(), ALL.len());
    }
}
