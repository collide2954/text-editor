//! The text of an issue or a comment as lines. Markdown stays as it is, except for the parts that are
//! only for the website.

use text_editor_interface::text::{plain, wrap};
use text_editor_interface::{Line, Piece, Tone};

/// Returns the lines of a comment that starts at the cell `start` and ends before `width`.
pub fn lines(text: &str, start: usize, width: usize) -> Vec<Line> {
    let cells = width.saturating_sub(start).max(20);
    let text = plain(&without_comments(text).replace('\t', "    "));
    let mut lines = Vec::new();
    let mut fence: Option<char> = None;
    let mut is_empty = true;
    for text in text.lines().map(str::trim_end) {
        // Several empty lines in a row look like the end of the comment.
        if text.is_empty() {
            is_empty |= lines.is_empty();
            if !is_empty {
                lines.push(Line::default());
            }
            is_empty = true;
            continue;
        }
        is_empty = false;
        let mark = ['`', '~'].into_iter().find(|mark| {
            text.trim_start().chars().take_while(|letter| letter == mark).count() >= 3
        });
        let tone = match (fence, mark) {
            (None, Some(mark)) => {
                fence = Some(mark);
                Tone::Quiet
            }
            (Some(own), Some(mark)) if own == mark => {
                fence = None;
                Tone::Quiet
            }
            (Some(_), _) => Tone::Plain,
            _ if text.starts_with('>') => Tone::Quiet,
            _ if is_heading(text) => Tone::Head,
            _ => Tone::Plain,
        };
        lines.extend(wrap(text, cells).into_iter().map(|text| {
            let pieces = vec![Piece::new(start, text, tone)];
            Line { pieces, ..Line::default() }
        }));
    }
    while lines.last().is_some_and(|line| line.pieces.is_empty()) {
        lines.pop();
    }
    lines
}

fn is_heading(text: &str) -> bool {
    let rest = text.trim_start_matches('#');
    (1..=6).contains(&(text.len() - rest.len())) && rest.starts_with(' ')
}

/// Removes the comments of HTML, which templates for issues contain. An unfinished one stays.
fn without_comments(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("<!--") {
        let Some((_, next)) = after.split_once("-->") else { break };
        kept.push_str(before);
        rest = next;
    }
    kept + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str) -> Vec<(String, Tone)> {
        let lines = lines(text, 4, 30);
        let piece = |line: &Line| {
            line.pieces.first().map_or((String::new(), Tone::Plain), |piece| {
                assert_eq!(piece.cell, 4);
                (piece.text.clone(), piece.tone)
            })
        };
        lines.iter().map(piece).collect()
    }

    #[test]
    fn markdown_stays_and_its_parts_have_tones() {
        let text = "## Problem\n<!-- Describe\nit -->\n\n\n> old words\nIt fails with a long explanation\r\n\n```rust\n# x\n```\n#5\n\n";
        let expected = [
            ("## Problem", Tone::Head),
            ("", Tone::Plain),
            ("> old words", Tone::Quiet),
            ("It fails with a long", Tone::Plain),
            ("explanation", Tone::Plain),
            ("", Tone::Plain),
            ("```rust", Tone::Quiet),
            ("# x", Tone::Plain),
            ("```", Tone::Quiet),
            ("#5", Tone::Plain),
        ];
        assert_eq!(texts(text), expected.map(|(text, tone)| (text.to_owned(), tone)));
        assert_eq!(texts("\n\n"), []);
        assert_eq!(texts("a <!-- b")[0].0, "a <!-- b");
    }

    #[test]
    fn hidden_characters_do_not_reach_the_window() {
        assert_eq!(texts("a\u{202e}b\u{1b}[31m\tc")[0].0, "ab\u{fffd}[31m    c");
    }
}
