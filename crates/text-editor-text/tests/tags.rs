use proptest::prelude::*;
use text_editor_text::{
    Blocks, Change, Document, Place, Selection, Selections, Signs, Syntax, Tags, Text,
};

const UNIT: &str = "  ";
const HTML: Blocks<'_> = Blocks::Tags(Tags::Html);
const JSX: Blocks<'_> = Blocks::Tags(Tags::Jsx);
const NOTE: Signs<'_> = Signs { start: "<!--", end: "-->" };

/// The syntax of code with strings in double quotes and comments in `/*` and `*/`.
fn syntax(text: &Text) -> impl Fn(Place) -> Syntax + use<> {
    let (text, whole) = (text.clone(), text.to_string());
    let letters: Vec<char> = whole.chars().collect();
    let mut kinds = Vec::new();
    let (mut now, mut ends) = (Syntax::Code, 0);
    for (index, letter) in letters.iter().enumerate() {
        let next = letters.get(index + 1);
        let before = index.checked_sub(1).map(|before| letters[before]);
        match (now, letter) {
            (Syntax::Code, '"') => now = Syntax::Literal,
            (Syntax::Code, '/') if next == Some(&'*') => now = Syntax::Comment,
            (Syntax::Literal, '"') => ends = index + 1,
            (Syntax::Comment, '/') if before == Some('*') => ends = index + 1,
            _ => {}
        }
        kinds.push(now);
        if ends == index + 1 {
            now = Syntax::Code;
        }
    }
    move |place| {
        let position = text.position(place);
        kinds.get(position).copied().unwrap_or(Syntax::Code)
    }
}

/// Reads a text with `|` at the cursor, or with one at each end of the selection.
fn read(marked: &str) -> Document {
    let parts: Vec<_> = marked.split('|').collect();
    let mut document = Document::new(Text::from(parts.concat().as_str()));
    let anchor = parts[0].chars().count();
    let head = if parts.len() > 2 { anchor + parts[1].chars().count() } else { anchor };
    document.select(&Selections::new(vec![Selection { anchor, head }]));
    document
}

fn after(text: &str, edit: impl Fn(&mut Document, &dyn Fn(Place) -> Syntax) -> Change) -> String {
    let mut document = read(text);
    let syntax = syntax(document.text());
    edit(&mut document, &syntax);
    let mut result: Vec<char> = document.text().to_string().chars().collect();
    result.insert(document.selections().primary().head, '|');
    result.into_iter().collect()
}

fn new_line(blocks: Blocks<'_>, text: &str) -> String {
    after(text, |document, syntax| document.new_line(UNIT, blocks, syntax))
}

fn close(blocks: Blocks<'_>, text: &str) -> String {
    after(text, |document, syntax| document.insert_closing('>', blocks, syntax))
}

/// The document after all its lines were indented again.
fn indented(blocks: Blocks<'_>, text: &str) -> String {
    let marked = format!("|{text}|");
    let mut document = read(&marked);
    let syntax = syntax(document.text());
    document.indent(UNIT, blocks, syntax);
    document.text().to_string()
}

fn commented(blocks: Blocks<'_>, signs: Signs<'_>, text: &str) -> String {
    let mut document = read(text);
    let syntax = syntax(document.text());
    document.toggle_comment(signs, blocks, syntax);
    document.text().to_string()
}

/// Checks a document with the right indentation: it stays the same, and it comes back after its
/// indentation is lost.
fn check(blocks: Blocks<'_>, text: &str) {
    assert_eq!(indented(blocks, text), text);
    let flat: Vec<_> = text.split('\n').map(str::trim_start).collect();
    assert_eq!(indented(blocks, &flat.join("\n")), text);
}

#[test]
fn a_line_break_follows_the_elements_of_html() {
    for (text, broken) in [
        ("<div>|</div>", "<div>\n  |\n</div>"),
        ("  <div>|", "  <div>\n    |"),
        ("  <p>a</p>|", "  <p>a</p>\n  |"),
        ("  <br>|", "  <br>\n  |"),
        ("  <img src=a />|", "  <img src=a />\n  |"),
        ("<DIV>|</div>", "<DIV>\n  |\n</div>"),
        ("<div>\n  a|</div>", "<div>\n  a\n|</div>"),
        ("<div>\n  <p>a</p>\n</div>|", "<div>\n  <p>a</p>\n</div>\n|"),
        ("<div>\n    <p>a\n    b</p>|", "<div>\n    <p>a\n    b</p>\n    |"),
        ("<ul>\n  <li>a|\n</ul>", "<ul>\n  <li>a\n    |\n</ul>"),
        ("<a|", "<a\n  |"),
        ("<a b=c|>d</a>", "<a b=c\n|>d</a>"),
        ("<!-- <div> -->|", "<!-- <div> -->\n|"),
        ("<!DOCTYPE html>|", "<!DOCTYPE html>\n|"),
        ("a < b|", "a < b\n|"),
        ("  (a|", "  (a\n  |"),
    ] {
        assert_eq!(new_line(HTML, text), broken, "{text}");
    }
}

#[test]
fn a_script_in_html_follows_its_brackets() {
    for (text, broken) in [
        ("<script>|</script>", "<script>\n  |\n</script>"),
        ("<script>\n  if (a) {|}", "<script>\n  if (a) {\n    |\n  }"),
        ("<script>\n  a(\"<div>\");|", "<script>\n  a(\"<div>\");\n  |"),
        ("<style>\n  a {|", "<style>\n  a {\n    |"),
    ] {
        assert_eq!(new_line(HTML, text), broken, "{text}");
    }
}

#[test]
fn whole_documents_get_their_indentation_back() {
    check(
        HTML,
        "<!DOCTYPE html>
<html>
  <head>
    <meta charset=utf-8>
    <link rel=a
      href=b>
    <title>a { b</title>
    <style>
      a {
        b: c;
      }
    </style>
    <script>
      if (a < b) {
        c(\"</div>\");
      }
    </script>
  </head>
  <body>
    <ul>
      <li>a
      <li>b
        <b>c</b>
      <li>d</li>
    </ul>
    <p>a
    <p>b
    <div
      class=a
      id=b
    >
      <br>
      <!-- <p> -->
      a
    </div>
  </body>
</html>
",
    );
    check(
        JSX,
        "const A = ({ b }) => {
  const c = b < 1 && 2 > d;
  return (
    <div className=\"c\">
      <B
        d={1}
        e={() => {
          f();
        }}
      />
      {b.map((g) => (
        <li key={g}>
          {g}
        </li>
      ))}
      <>
        a
      </>
      <C.D x={<i>1</i>}>b</C.D>
    </div>
  );
};
",
    );
}

#[test]
fn an_element_that_keeps_its_spaces_is_not_changed() {
    let text = "<div>\n  <pre>\n a\n     b\n</pre>\n  <textarea>\n c\n</textarea>\n</div>";
    let done = indented(HTML, text);
    assert!(done.contains("\n a\n     b\n"), "{done}");
    assert!(done.contains("\n c\n"), "{done}");
}

#[test]
fn a_line_break_follows_the_elements_of_jsx() {
    for (text, broken) in [
        ("return <div>|</div>;", "return <div>\n  |\n</div>;"),
        ("  <A>|", "  <A>\n    |"),
        ("  <A />|", "  <A />\n  |"),
        ("  <>|</>", "  <>\n    |\n  </>"),
        ("<A b={() => {|}}>", "<A b={() => {\n  |\n}}>"),
        ("a < b|", "a < b\n|"),
        ("f<T>(a)|", "f<T>(a)\n|"),
        ("const a = <T,>(b) => c|", "const a = <T,>(b) => c\n|"),
        ("\"<A>\"|", "\"<A>\"\n|"),
        ("/* <A> */|", "/* <A> */\n|"),
        ("  {|", "  {\n    |"),
    ] {
        assert_eq!(new_line(JSX, text), broken, "{text}");
    }
}

#[test]
fn the_end_of_a_tag_moves_its_line() {
    for (blocks, text, closed) in [
        (HTML, "<div>\n  </div|", "<div>\n</div>|"),
        (HTML, "  <a\n    b\n    |", "  <a\n    b\n  >|"),
        (HTML, "<div>\n  a</div|", "<div>\n  a</div>|"),
        (HTML, "<ul>\n  <li>a\n    <li|", "<ul>\n  <li>a\n  <li>|"),
        (HTML, "  </b|", "  </b>|"),
        (HTML, "  a |", "  a >|"),
        (JSX, "return (\n  <A\n    b\n    /|", "return (\n  <A\n    b\n  />|"),
        (JSX, "<>\n  </|", "<>\n</>|"),
        (JSX, "(a) =|", "(a) =>|"),
        (JSX, "if (a\n  |", "if (a\n  >|"),
    ] {
        assert_eq!(close(blocks, text), closed, "{text}");
    }
}

#[test]
fn a_comment_has_the_delimiters_of_its_place() {
    let line = Signs::line("//");
    for (blocks, signs, code, comment) in [
        (HTML, NOTE, "  <b|>a</b>", "  <!-- <b>a</b> -->"),
        (HTML, NOTE, "|<p>\n  a\n\n</p>|", "<!-- <p> -->\n<!--   a -->\n\n<!-- </p> -->"),
        (HTML, NOTE, "<script>\n  a|()\n</script>", "<script>\n  // a()\n</script>"),
        (HTML, NOTE, "<style>\n  a| {}\n</style>", "<style>\n  /* a {} */\n</style>"),
        (JSX, line, "  a|();", "  // a();"),
        (JSX, line, "<A>\n  <B| />\n</A>", "<A>\n  {/* <B /> */}\n</A>"),
        (JSX, line, "<A>\n  {a(\n    b|\n  )}\n</A>", "<A>\n  {a(\n    // b\n  )}\n</A>"),
        (JSX, line, "<A\n  b|={1}\n>\n</A>", "<A\n  // b={1}\n>\n</A>"),
        (HTML, NOTE, "|", "<!--  -->"),
    ] {
        assert_eq!(commented(blocks, signs, code), comment, "{code}");
        let line = code[..code.find('|').unwrap()].matches('\n').count();
        let mut marked: Vec<_> = comment.split('\n').map(ToOwned::to_owned).collect();
        if code.matches('|').count() == 2 {
            marked[0].insert(0, '|');
            marked.last_mut().unwrap().push('|');
        } else {
            marked[line].push('|');
        }
        let back = commented(blocks, signs, &marked.join("\n"));
        assert_eq!(back, code.replace('|', ""), "{comment}");
    }
}

proptest! {
    #[test]
    fn any_mix_of_tags_can_be_edited(
        parts in prop::collection::vec(prop::sample::select(&[
            "<a>", "</a>", "<li>", "<br>", "<a", ">", "/>", "</", "<", "<>", "</>", "{", "}", "\"",
            "=", "\n", "  ", "é", "<!--", "-->", "<script>", "</script>", "<pre>", "b", "/*", "*/",
        ][..]), 0..30),
        at in any::<prop::sample::Index>(),
        is_html in any::<bool>(),
        action in 0..4,
    ) {
        let text = parts.concat();
        let mut document = Document::new(Text::from(text.as_str()));
        let cursor = Selection::cursor(at.index(document.text().len() + 1));
        document.select(&Selections::new(vec![cursor]));
        let before = document.text().clone();
        let (syntax, blocks) = (syntax(&before), if is_html { HTML } else { JSX });
        let change = match action {
            0 => document.new_line(UNIT, blocks, &syntax),
            1 => document.indent(UNIT, blocks, &syntax),
            2 => document.insert_closing('>', blocks, &syntax),
            _ => document.toggle_comment(NOTE, blocks, &syntax),
        };
        let mut copy = before.clone();
        change.apply(&mut copy).unwrap();
        prop_assert_eq!(&copy, document.text());
        document.undo();
        prop_assert_eq!(&before, document.text());
    }
}
