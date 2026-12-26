//! The citations in a document, such as `[@garcia2019growth; @osei2011dunes]`.

use text_editor_interface::TextEdit;

/// Returns the edit that cites a key at a position, or `None` if the citation there has it already. A
/// key joins the citation around the cursor, or the one that ends at the cursor.
pub fn insertion(text: &str, position: u32, key: &str) -> Option<TextEdit> {
    let letters: Vec<char> = text.chars().collect();
    let position = usize::try_from(position).unwrap_or(usize::MAX).min(letters.len());
    let after_group = position.checked_sub(1).filter(|end| letters[*end] == ']');
    let around = opening(&letters, position).and_then(|start| Group::at(&letters, start));
    let before = after_group
        .and_then(|end| opening(&letters, end))
        .and_then(|start| Group::at(&letters, start));
    if let Some(Group { start, end }) = around.or(before.filter(|group| group.end + 1 == position))
    {
        let content: String = letters[start..end].iter().collect();
        if cited(&content).any(|own| own == key) {
            return None;
        }
        let kept = content.trim_end();
        let at = start + kept.chars().count();
        let text = match kept {
            "" => format!("@{key}"),
            _ if kept.ends_with(';') => format!(" @{key}"),
            _ => format!("; @{key}"),
        };
        return Some(edit(at, end, text));
    }
    let is_open = |letter: &char| {
        letter.is_whitespace() || "([{-/\u{2013}\u{2014}\"'\u{201c}".contains(*letter)
    };
    let gap = position.checked_sub(1).is_some_and(|before| !is_open(&letters[before]));
    Some(edit(position, position, format!("{}[@{key}]", if gap { " " } else { "" })))
}

fn edit(start: usize, end: usize, text: String) -> TextEdit {
    let number = |place: usize| u32::try_from(place).unwrap_or(u32::MAX);
    TextEdit { start: number(start), end: number(end), text }
}

/// The content of the brackets around citations.
struct Group {
    start: usize,
    end: usize,
}

impl Group {
    /// Returns the group whose bracket opens at a position. Empty brackets are a group too, but a link,
    /// an image or a footnote is not.
    fn at(letters: &[char], open: usize) -> Option<Self> {
        let is_other = open.checked_sub(1).is_some_and(|before| "^!\\".contains(letters[before]));
        let start = open + 1;
        let mut depth = 0;
        let mut line = letters[start..].iter().enumerate();
        let length = line.find_map(|(at, letter)| match letter {
            ']' if depth == 0 => Some(Some(at)),
            ']' => {
                depth -= 1;
                None
            }
            '[' => {
                depth += 1;
                None
            }
            '\n' if letters.get(start + at + 1) == Some(&'\n') => Some(None),
            _ => None,
        })??;
        let end = start + length;
        let is_link = letters.get(end + 1).is_some_and(|next| "({[:".contains(*next));
        let content: String = letters[start..end].iter().collect();
        let is_group = content.trim().is_empty() || cited(&content).next().is_some();
        (is_group && !is_other && !is_link).then_some(Self { start, end })
    }
}

/// Returns the position of the bracket that is open at a position of the same paragraph.
fn opening(letters: &[char], position: usize) -> Option<usize> {
    let mut depth = 0;
    for at in (0..position).rev() {
        match letters[at] {
            '[' if depth == 0 => return Some(at),
            '[' => depth -= 1,
            ']' => depth += 1,
            '\n' if letters.get(at + 1) == Some(&'\n') => return None,
            _ => {}
        }
    }
    None
}

/// Returns the keys in the content of a group.
fn cited(content: &str) -> impl Iterator<Item = &str> {
    content.match_indices('@').filter_map(|(at, _)| {
        // The sign in a mail address follows a letter.
        let is_start = !content[..at].ends_with(char::is_alphanumeric);
        let rest = content[at + 1..].trim_start_matches('{');
        let is_letter = |letter: char| letter.is_alphanumeric() || letter == '_';
        let end = rest.find(|letter| !is_letter(letter) && !":.#$%&-+?<>~/".contains(letter));
        let key = rest[..end.unwrap_or(rest.len())].trim_end_matches(|letter| !is_letter(letter));
        (is_start && !key.is_empty()).then_some(key)
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use text_editor_interface::edited;

    use super::*;

    /// Cites `new` at the bar in the text.
    fn cite(text: &str) -> String {
        let at = text.find('|').unwrap();
        let position = u32::try_from(text[..at].chars().count()).unwrap();
        let text = text.replacen('|', "", 1);
        match insertion(&text, position, "new") {
            Some(edit) => edited(&text, &[edit]),
            None => "the same".into(),
        }
    }

    #[test]
    fn a_citation_stands_in_brackets() {
        for (text, expected) in [
            ("", "[@new]"),
            ("\u{e9}t\u{e9}|.", "\u{e9}t\u{e9} [@new]."),
            ("a |b", "a [@new]b"),
            ("(|)", "([@new])"),
            ("[|]", "[@new]"),
            ("[a link|](b)", "[a link [@new]](b)"),
            ("[a@b.org|](b)", "[a@b.org [@new]](b)"),
            ("^[see |]", "^[see [@new]]"),
            ("^[see @a, |]", "^[see @a, [@new]]"),
            ("[@a]\n\nb|", "[@a]\n\nb [@new]"),
            ("[@a\n\nb|]", "[@a\n\nb [@new]]"),
            ("[@a] |", "[@a] [@new]"),
        ] {
            let text = if text.contains('|') { text.to_owned() } else { format!("{text}|") };
            assert_eq!(cite(&text), expected);
        }
    }

    #[test]
    fn a_second_citation_joins_the_first() {
        for (text, expected) in [
            ("a [@a]|.", "a [@a; @new]."),
            ("a [@a|].", "a [@a; @new]."),
            ("[|@a]", "[@a; @new]"),
            ("[@a; |]", "[@a; @new]"),
            ("[@a;|]", "[@a; @new]"),
            ("[see @a, p. 3; |@b]", "[see @a, p. 3; @b; @new]"),
            ("[-@a|\n@b]", "[-@a\n@b; @new]"),
            ("^[see [@a|]]", "^[see [@a; @new]]"),
        ] {
            assert_eq!(cite(text), expected);
        }
    }

    #[test]
    fn a_key_is_only_once_in_a_citation() {
        for text in ["[@new|]", "[@a; @new, p. 3]|", "[@{new}; @a|]", "[-@new.|]"] {
            assert_eq!(cite(text), "the same", "{text}");
        }
        assert_eq!(cite("[@newer|]"), "[@newer; @new]");
    }

    proptest! {
        #[test]
        fn a_citation_works_at_each_position(text in "[\\[\\]@a;\\n^( \u{e9}]{0,20}", position in 0..25_u32) {
            if let Some(edit) = insertion(&text, position, "new") {
                let new = edited(&text, &[edit]);
                prop_assert!(new.contains("@new"));
            }
        }
    }
}
