//! Conversion of an LSP hover result to a title and documentation.

use serde_json::Value;

/// Splits the contents of a hover result into the signature of the item, on one line, and its
/// documentation.
pub fn describe(contents: &Value, name: &str) -> (String, String) {
    let markdown = markdown(contents);
    let mut signature: Vec<Vec<&str>> = Vec::new();
    let mut text = Vec::new();
    let mut is_signature = true;
    let mut fence = None;
    for line in markdown.lines() {
        let mark = line.trim();
        match fence {
            Some(open) if mark == open => fence = None,
            Some(_) if is_signature => signature.last_mut().into_iter().for_each(|b| b.push(line)),
            Some(_) => text.push(line.to_owned()),
            None if mark.starts_with("```") => {
                fence = Some(&mark[..mark.len() - mark.trim_start_matches('`').len()]);
                if is_signature {
                    signature.push(Vec::new());
                }
            }
            None if is_signature && mark.is_empty() => {}
            None if is_signature && mark == "---" => is_signature = signature.is_empty(),
            None => {
                is_signature = false;
                text.push(without_links(line));
            }
        }
    }
    let title = title(&signature, name).or_else(|| text.first().cloned()).unwrap_or_default();
    (title.trim().to_owned(), text.join("\n").trim_matches('\n').to_owned())
}

/// Returns the contents of a hover result as Markdown. They are a string, a `MarkupContent`, code
/// with its language, or a list of these.
fn markdown(contents: &Value) -> String {
    if let Some(all) = contents.as_array() {
        return all.iter().map(markdown).collect::<Vec<_>>().join("\n\n");
    }
    let value = contents["value"].as_str().or(contents.as_str()).unwrap_or_default();
    if contents["language"].is_string() {
        return format!("```\n{value}\n```");
    }
    value.to_owned()
}

fn title(signature: &[Vec<&str>], name: &str) -> Option<String> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let names = |line: &&str| line.split(|c| !is_word(c)).any(|word| word == name);
    let naming = |block: &Vec<_>| block.iter().position(names);
    // If no line contains the name, the title is the last line that starts an item.
    let starts = |line: &&str| line.starts_with(is_word) && !line.starts_with("where");
    let starting = |block: &Vec<_>| block.iter().rposition(starts);
    let find = |line: &dyn Fn(&Vec<_>) -> Option<usize>| {
        signature.iter().rev().find_map(|block| Some(&block[line(block)?..]))
    };
    let lines = find(&naming).or_else(|| find(&starting))?;
    let mut title = lines[0].trim().to_owned();
    if title.ends_with('(') {
        for line in lines[1..].iter().map(|line| line.trim()) {
            if line.starts_with(')') {
                title = title.trim_end_matches(',').to_owned() + line;
                break;
            }
            title += if title.ends_with('(') { "" } else { " " };
            title += line;
        }
    }
    Some(title.trim_end_matches('{').to_owned())
}

/// Replaces each Markdown link with its text, because URLs are long. Inline code is unchanged,
/// because it can look like a link.
fn without_links(line: &str) -> String {
    let is_code = |before: &str| before.matches('`').count() % 2 == 1;
    let (mut rest, mut kept) = (line, String::new());
    while let Some(middle) = rest.find("](") {
        let end = closing(&rest[middle + 2..]).map_or(rest.len(), |end| middle + 2 + end + 1);
        match opening(&rest[..middle]).filter(|&start| !is_code(&rest[..start])) {
            Some(start) => kept.extend([&rest[..start], &rest[start + 1..middle]]),
            None => kept.push_str(&rest[..end]),
        }
        rest = &rest[end..];
    }
    kept + rest
}

/// Returns the index of the `)` that ends the URL of a link. The URL can contain pairs of
/// parentheses. If they are unbalanced, the first `)` ends it.
fn closing(text: &str) -> Option<usize> {
    let mut open = 0;
    let end = text.char_indices().find_map(|(index, c)| {
        match c {
            '(' => open += 1,
            ')' if open == 0 => return Some(index),
            ')' => open -= 1,
            _ => {}
        }
        None
    });
    end.or_else(|| text.find(')'))
}

/// Returns the index of the last `[` without a matching `]`.
fn opening(text: &str) -> Option<usize> {
    let mut closed = 0;
    text.char_indices().rev().find_map(|(index, c)| {
        match c {
            ']' => closed += 1,
            '[' if closed == 0 => return Some(index),
            '[' => closed -= 1,
            _ => {}
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn describe_markdown(markdown: &str, name: &str) -> (String, String) {
        describe(&json!({ "kind": "markdown", "value": markdown }), name)
    }

    #[test]
    fn a_method_has_its_line_and_its_documentation() {
        let markdown = "\n```rust\nalloc::vec::Vec\n```\n\n```rust\nimpl<T> Vec<T>\n\
            pub fn push(&mut self, value: T)\n```\n\n---\n\nAdds to a \
            [`[T]`](https://a.b/c) at [once](x) `a[0](b)`.\n\n# Examples\n\n```rust\nv.push(1);\n```\n";
        let (title, text) = describe_markdown(markdown, "push");
        assert_eq!(title, "pub fn push(&mut self, value: T)");
        assert_eq!(text, "Adds to a `[T]` at once `a[0](b)`.\n\n# Examples\n\nv.push(1);");
    }

    #[test]
    fn the_address_of_a_link_can_have_brackets() {
        let words = [
            ("See [Trie](https://a.b/Trie_(tree)) for (more).", "See Trie for (more)."),
            ("See [Trie](https://a.b/Trie_(tree) for more.", "See Trie for more."),
            ("See [Trie](https://a.b/Trie", "See Trie"),
        ];
        for (line, expected) in words {
            assert_eq!(without_links(line), expected);
        }
    }

    #[test]
    fn a_long_signature_becomes_one_line() {
        let markdown = "```rust\npub fn long(\n    a: u8,\n    b: u8,\n) -> u8\n```";
        let title = "pub fn long(a: u8, b: u8) -> u8";
        assert_eq!(describe_markdown(markdown, "long"), (title.into(), String::new()));
    }

    #[test]
    fn a_type_has_the_line_where_it_starts() {
        let markdown = "```rust\nstruct List {\n    next: Option<Box<List>>,\n}\n```";
        assert_eq!(describe_markdown(markdown, "List").0, "struct List");
        assert_eq!(describe_markdown(markdown, "Self").0, "struct List");
    }

    #[test]
    fn documentation_can_start_with_code() {
        let markdown = "```rust\nfn a()\n```\n---\n````\n```\nx\n```\n````";
        assert_eq!(describe_markdown(markdown, "a"), ("fn a()".into(), "```\nx\n```".into()));
    }

    #[test]
    fn old_servers_write_other_shapes() {
        let code = json!({ "language": "rust", "value": "let a: u8" });
        let expected = ("let a: u8".to_owned(), "A number.".to_owned());
        assert_eq!(describe(&json!([code, "A number."]), "a"), expected);
        assert_eq!(describe(&json!("one\ntwo"), "a"), ("one".into(), "one\ntwo".into()));
        assert_eq!(describe(&Value::Null, "a"), (String::new(), String::new()));
    }
}
