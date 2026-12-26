#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use std::fs;

use shared::{bring, go, plugin, python, rust, talk};
use text_editor_protocol::{Call, Event, FileId, FromHost, Kind, Span};
use text_editor_text::{Change, Edit, Text};

/// The colors of the Rust plugin after some changes.
fn colors(name: &str, text: &str, changes: Vec<Change>) -> Vec<Vec<Span>> {
    colors_of(&rust(), name, text, changes)
}

/// The colors of a plugin after some changes, put together as the window does it.
fn colors_of(plugin: &[u8], name: &str, text: &str, changes: Vec<Change>) -> Vec<Vec<Span>> {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(name);
    fs::write(&path, text).unwrap();
    let path = path.to_str().unwrap().to_owned();
    let count = changes.len() as u64;
    let mut calls = bring(plugin).to_vec();
    calls.push(Call::Open { path });
    calls.extend(changes.into_iter().map(|change| Call::Edit { file: FileId(0), change }));
    let mut all = Vec::new();
    let mut newest = 0;
    for message in talk(folder.path(), calls) {
        match message {
            FromHost::Event(Event::Colors { edits, first, removed, lines, .. }) => {
                all.splice(first..first + removed, lines);
                newest = edits;
            }
            FromHost::Event(Event::Notice(notice)) => panic!("{notice}"),
            _ => {}
        }
    }
    assert!(all.is_empty() || newest == count);
    all
}

fn kinds(line: &[Span], text: &str) -> Vec<(String, Kind)> {
    let part = |span: &Span| {
        let length = (span.end - span.start) as usize;
        text.chars().skip(span.start as usize).take(length).collect()
    };
    line.iter().map(|span| (part(span), span.kind)).collect()
}

#[test]
fn a_rust_file_has_the_colors_of_its_grammar() {
    let text = "// é\nfn main() { let a = \"é\"; }";
    let lines = colors("a.rs", text, Vec::new());
    assert_eq!(kinds(&lines[0], "// é"), [("// é".into(), Kind::Comment)]);
    let second = kinds(&lines[1], text.lines().nth(1).unwrap());
    let expected = [
        ("fn", Kind::Keyword),
        ("main", Kind::Function),
        ("let", Kind::Keyword),
        ("\"é\"", Kind::Text),
    ];
    assert_eq!(second, expected.map(|(text, kind)| (text.to_owned(), kind)));
}

/// Checks each line against its highlighted parts and their kinds.
fn check_python(lines: &[(&str, &[(&str, Kind)])]) {
    let text = lines.iter().map(|(line, _)| *line).collect::<Vec<_>>().join("\n");
    for name in ["a.py", "a.pyi"] {
        let found = colors_of(&python(), name, &text, Vec::new());
        assert_eq!(found.len(), lines.len());
        for (spans, (line, expected)) in found.iter().zip(lines) {
            let expected = expected.iter().map(|(part, kind)| ((*part).to_owned(), *kind));
            assert_eq!(kinds(spans, line), expected.collect::<Vec<_>>(), "{line}");
        }
    }
}

#[test]
fn a_python_file_has_the_colors_of_its_grammar() {
    use Kind::{Attribute, Comment, Constant, Function, Keyword, Text, Type};
    check_python(&[
        ("# %% é", &[("# %% é", Comment)]),
        ("from os import path as p", &[("from", Keyword), ("import", Keyword), ("as", Keyword)]),
        ("MAX_2 = 1.5", &[("MAX_2", Constant), ("1.5", Constant)]),
        ("@app.get('/')", &[("@app.get", Attribute), ("'/'", Text)]),
        ("@cache", &[("@cache", Attribute)]),
        (
            "async def add(a: int, *, b: str | None = None) -> list[np.array]:",
            &[
                ("async", Keyword),
                ("def", Keyword),
                ("add", Function),
                ("int", Type),
                ("str", Type),
                ("None", Constant),
                ("None", Constant),
                ("list", Type),
                ("array", Type),
            ],
        ),
        (
            "    return not a.go(b) and Path('x\\n')",
            &[
                ("return", Keyword),
                ("not", Keyword),
                ("go", Function),
                ("and", Keyword),
                ("Path", Type),
                ("'x", Text),
                ("\\n", Constant),
                ("'", Text),
            ],
        ),
        (
            "class point(Base): ...",
            &[("class", Keyword), ("point", Type), ("Base", Type), ("...", Constant)],
        ),
        ("type A = int", &[("type", Keyword), ("A", Type), ("int", Type)]),
        ("type = a", &[]),
    ]);
}

#[test]
fn code_in_a_python_string_is_not_highlighted_as_text() {
    use Kind::{Constant, Function, Keyword, Text};
    check_python(&[(
        "f'a {b:.2f} {len(c)!r} {{ {d if e else 1}'",
        &[
            ("f'a ", Text),
            (":.2f", Text),
            (" ", Text),
            ("len", Function),
            ("!r", Text),
            (" ", Text),
            ("{{", Constant),
            (" ", Text),
            ("if", Keyword),
            ("else", Keyword),
            ("1", Constant),
            ("'", Text),
        ],
    )]);
}

/// Checks the colors of each line of a file.
fn check(id: &str, name: &str, lines: &[(&str, &[(&str, Kind)])]) {
    let text: Vec<_> = lines.iter().map(|(text, _)| *text).collect();
    let found = colors_of(&plugin(id), name, &text.join("\n"), Vec::new());
    for ((text, expected), line) in lines.iter().zip(&found) {
        let own: Vec<_> = kinds(line, text);
        let own: Vec<_> = own.iter().map(|(part, kind)| (part.as_str(), *kind)).collect();
        assert_eq!(own, *expected, "{text}");
    }
    assert_eq!(found.len(), lines.len());
}

/// Lines that have the same colors in JavaScript and in TypeScript.
const SCRIPT: &[(&str, &[(&str, Kind)])] = {
    use Kind::{Attribute, Comment, Constant, Function, Keyword, Text, Type};
    &[
        (
            "import { a as B } from \"c\"; // é",
            &[
                ("import", Keyword),
                ("as", Keyword),
                ("B", Type),
                ("from", Keyword),
                ("\"c\"", Text),
                ("// é", Comment),
            ],
        ),
        (
            "const go = async (a) => a?.b(MAX_2, 1.5e3) ?? null;",
            &[
                ("const", Keyword),
                ("go", Function),
                ("async", Keyword),
                ("b", Function),
                ("MAX_2", Constant),
                ("1.5e3", Constant),
                ("null", Constant),
            ],
        ),
        (
            "let s = `a ${this.b(\"c\")} \\n`;",
            &[
                ("let", Keyword),
                ("`a ", Text),
                ("this", Keyword),
                ("b", Function),
                ("\"c\"", Text),
                (" ", Text),
                ("\\n", Constant),
                ("`", Text),
            ],
        ),
        ("x = new URL(/[/{]+/g, y.z);", &[("new", Keyword), ("URL", Type), ("/[/{]+/g", Text)]),
        (
            "function* f() { yield { g: () => 1, h: 2 }; }",
            &[
                ("function", Keyword),
                ("f", Function),
                ("yield", Keyword),
                ("g", Function),
                ("1", Constant),
                ("2", Constant),
            ],
        ),
        (
            "@a.b(1) class C extends D {",
            &[
                ("@a.b", Attribute),
                ("1", Constant),
                ("class", Keyword),
                ("C", Type),
                ("extends", Keyword),
                ("D", Type),
            ],
        ),
        (
            "  static #e() { super.f(); } }",
            &[("static", Keyword), ("#e", Function), ("super", Keyword), ("f", Function)],
        ),
    ]
};

#[test]
fn a_javascript_file_has_the_colors_of_its_grammar() {
    use Kind::{Attribute, Constant, Keyword, Tag, Text, Type};
    let elements: &[(&str, &[(&str, Kind)])] = &[
        (
            "const a = <Menu.Item b=\"c\" d={1}>if &amp; <em>{e}</em></Menu.Item>;",
            &[
                ("const", Keyword),
                ("Menu.Item", Tag),
                ("b", Attribute),
                ("\"c\"", Text),
                ("d", Attribute),
                ("1", Constant),
                ("&amp;", Constant),
                ("em", Tag),
                ("em", Tag),
                ("Menu.Item", Tag),
            ],
        ),
        ("return a < B && <><Br /></>;", &[("return", Keyword), ("B", Type), ("Br", Tag)]),
    ];
    let lines = [SCRIPT, elements].concat();
    for name in ["a.js", "a.jsx", "a.mjs", "a.cjs"] {
        check("javascript", name, &lines);
    }
}

#[test]
fn a_typescript_file_has_the_colors_of_its_grammar() {
    use Kind::{Attribute, Function, Keyword, Tag, Text, Type};
    let types: &[(&str, &[(&str, Kind)])] = &[
        (
            "abstract class A<T> implements b { private c?: string[]; d = () => {}; }",
            &[
                ("abstract", Keyword),
                ("class", Keyword),
                ("A", Type),
                ("T", Type),
                ("implements", Keyword),
                ("b", Type),
                ("private", Keyword),
                ("string", Type),
                ("d", Function),
            ],
        ),
        (
            "type e = { readonly [f in keyof g]: void } | \"h\";",
            &[
                ("type", Keyword),
                ("e", Type),
                ("readonly", Keyword),
                ("f", Type),
                ("in", Keyword),
                ("keyof", Keyword),
                ("g", Type),
                ("void", Type),
                ("\"h\"", Text),
            ],
        ),
        (
            "function i(j: unknown): j is k { return j as k; }",
            &[
                ("function", Keyword),
                ("i", Function),
                ("unknown", Type),
                ("is", Keyword),
                ("k", Type),
                ("return", Keyword),
                ("as", Keyword),
                ("k", Type),
            ],
        ),
    ];
    let cast: (&str, &[(&str, Kind)]) =
        ("let l = <string>m;", &[("let", Keyword), ("string", Type)]);
    let element: (&str, &[(&str, Kind)]) =
        ("let l = <m n={o} />;", &[("let", Keyword), ("m", Tag), ("n", Attribute)]);
    for name in ["a.ts", "a.mts", "a.cts"] {
        check("typescript", name, &[SCRIPT, types, &[cast]].concat());
    }
    check("typescript", "a.tsx", &[SCRIPT, types, &[element]].concat());
}

#[test]
fn an_html_file_has_the_colors_of_its_scripts_and_styles() {
    use Kind::{Attribute, Comment, Constant, Function, Keyword, Tag, Text, Type};
    let lines: &[(&str, &[(&str, Kind)])] = &[
        ("<!DOCTYPE html>", &[("<!DOCTYPE html>", Constant)]),
        (
            "<p class=\"a\" hidden>if &lt; é</p>",
            &[
                ("p", Tag),
                ("class", Attribute),
                ("\"a\"", Text),
                ("hidden", Attribute),
                ("&lt;", Constant),
                ("p", Tag),
            ],
        ),
        (
            "<!-- <b> --><style>/* é",
            &[("<!-- <b> -->", Comment), ("style", Tag), ("/* é", Comment)],
        ),
        (
            "*/ .a:hover, #b { color: #fff; margin: 1px }</style>é<script>f(\"é\")",
            &[
                ("*/", Comment),
                ("a", Type),
                ("hover", Attribute),
                ("b", Type),
                ("#fff", Constant),
                ("1px", Constant),
                ("style", Tag),
                ("script", Tag),
                ("f", Function),
                ("\"é\"", Text),
            ],
        ),
        (
            "if (a) b();</script><i>",
            &[("if", Keyword), ("b", Function), ("script", Tag), ("i", Tag)],
        ),
    ];
    check("html", "a.html", lines);
    check("html", "a.htm", lines);
}

#[test]
fn colors_in_html_after_changes_equal_those_of_the_finished_text() {
    let start = "<p>a</p>\n<script>\nlet a = 1;\n</script>\n<style>\na { b: c }\n</style>\n";
    let changes = [
        // In the script, before it, and then its end is gone and comes back
        vec![Edit::new(23..24, "b(\"é\")")],
        vec![Edit::new(3..3, "é\n")],
        vec![Edit::new(42..43, "")],
        vec![Edit::new(42..42, "<")],
    ];
    let changes = changes.map(|edits| Change::new(edits).unwrap()).to_vec();
    for count in 1..=changes.len() {
        let mut text = Text::from(start);
        for change in &changes[..count] {
            change.apply(&mut text).unwrap();
        }
        let finished = colors_of(&plugin("html"), "a.html", &text.to_string(), Vec::new());
        let own = colors_of(&plugin("html"), "a.html", start, changes[..count].to_vec());
        assert_eq!(own, finished, "{text}");
    }
}

#[test]
fn the_plugins_share_the_same_rules() {
    let read = |name: &str| fs::read_to_string(format!("../../plugins/languages/{name}")).unwrap();
    let script = read("javascript/highlights.scm");
    assert_eq!(read("typescript/javascript.scm"), script);
    assert_eq!(read("html/javascript.scm"), script);
    assert_eq!(read("typescript/jsx.scm"), read("javascript/jsx.scm"));
}

#[test]
fn a_go_file_has_the_colors_of_its_grammar() {
    let text =
        "// é\npackage a\n\nfunc (b *B) C(d int) bool {\n\treturn len(\"é\\n\") > 1 && d.e(nil)\n}";
    let lines = colors_of(&go(), "a.go", text, Vec::new());
    let lines: Vec<_> =
        lines.iter().zip(text.lines()).map(|(line, text)| kinds(line, text)).collect();
    let expected = [
        vec![("// é", Kind::Comment)],
        vec![("package", Kind::Keyword)],
        vec![],
        vec![
            ("func", Kind::Keyword),
            ("B", Kind::Type),
            ("C", Kind::Function),
            ("int", Kind::Type),
            ("bool", Kind::Type),
        ],
        vec![
            ("return", Kind::Keyword),
            ("len", Kind::Function),
            ("\"é", Kind::Text),
            ("\\n", Kind::Constant),
            ("\"", Kind::Text),
            ("1", Kind::Constant),
            ("e", Kind::Function),
            ("nil", Kind::Constant),
        ],
        vec![],
    ];
    let named = |line: Vec<(&str, Kind)>| -> Vec<_> {
        line.into_iter().map(|(text, kind)| (text.to_owned(), kind)).collect()
    };
    assert_eq!(lines, expected.map(named));
}

#[test]
fn a_toml_file_has_the_colors_of_its_grammar() {
    use Kind::{Comment, Constant, Keyword, Text, Type};
    let lines: &[(&str, &[(&str, Kind)])] = &[
        ("# é", &[("# é", Comment)]),
        (
            "name = \"a\\n\" # b",
            &[("name", Type), ("\"a", Text), ("\\n", Constant), ("\"", Text), ("# b", Comment)],
        ),
        ("[package]", &[("package", Keyword)]),
        ("[a.'b c'.d]", &[("a.'b c'.d", Keyword)]),
        ("[[bin]]", &[("bin", Keyword)]),
        ("\"a b\".c = 'é'", &[("\"a b\".c", Type), ("'é'", Text)]),
        (
            "n = [1, -2.5, true]",
            &[("n", Type), ("1", Constant), ("-2.5", Constant), ("true", Constant)],
        ),
        (
            "t = { a = 0xff, b = \"c\" }",
            &[("t", Type), ("a", Type), ("0xff", Constant), ("b", Type), ("\"c\"", Text)],
        ),
        ("d = 1979-05-27T07:32:00Z", &[("d", Type), ("1979-05-27T07:32:00Z", Constant)]),
        ("e = 1979-05-27", &[("e", Type), ("1979-05-27", Constant)]),
        ("f = 07:32:00", &[("f", Type), ("07:32:00", Constant)]),
        ("s = \"\"\"", &[("s", Type), ("\"\"\"", Text)]),
        ("[no] # comment", &[("[no] # comment", Text)]),
        ("\"\"\"", &[("\"\"\"", Text)]),
    ];
    check("toml-json-yaml", "a.toml", lines);
    check("toml-json-yaml", "Cargo.lock", lines);
}

#[test]
fn a_json_file_has_the_colors_of_its_grammar() {
    use Kind::{Comment, Constant, Text, Type};
    let lines: &[(&str, &[(&str, Kind)])] = &[
        ("{", &[]),
        ("  \"é\": \"a\\n\",", &[("\"é\"", Type), ("\"a", Text), ("\\n", Constant), ("\"", Text)]),
        (
            "  \"a\": [\"b\", 1, -2.5e3],",
            &[("\"a\"", Type), ("\"b\"", Text), ("1", Constant), ("-2.5e3", Constant)],
        ),
        ("  \"c\": { \"d\": true },", &[("\"c\"", Type), ("\"d\"", Type), ("true", Constant)]),
        ("  // é", &[("// é", Comment)]),
        ("  \"e\": null", &[("\"e\"", Type), ("null", Constant)]),
        ("}", &[]),
    ];
    for name in ["a.json", "a.jsonc", "a.webmanifest", "flake.lock", "tsconfig.json"] {
        check("toml-json-yaml", name, lines);
    }
}

#[test]
fn a_yaml_file_has_the_colors_of_its_grammar() {
    use Kind::{Comment, Constant, Function, Keyword, Text, Type};
    let lines: &[(&str, &[(&str, Kind)])] = &[
        ("%YAML 1.2", &[("%YAML 1.2", Keyword)]),
        ("---", &[]),
        ("# é #3584e4", &[("# é #3584e4", Comment)]),
        ("name: a b", &[("name", Type), ("a b", Text)]),
        (
            "\"on\": [push, 'é', \"\\n\"]",
            &[
                ("\"on\"", Type),
                ("push", Text),
                ("'é'", Text),
                ("\"", Text),
                ("\\n", Constant),
                ("\"", Text),
            ],
        ),
        ("jobs: &all", &[("jobs", Type), ("&all", Function)]),
        ("  - uses: a/b@v1 # c", &[("uses", Type), ("a/b@v1", Text), ("# c", Comment)]),
        (
            "    with: { d: 1, e: 2.5 }",
            &[("with", Type), ("d", Type), ("1", Constant), ("e", Type), ("2.5", Constant)],
        ),
        ("  - if: true", &[("if", Type), ("true", Constant)]),
        ("    run: |", &[("run", Type), ("|", Keyword)]),
        ("      a: b # no comment", &[("      a: b # no comment", Text)]),
        ("  - *all", &[("*all", Function)]),
        ("tag: !!str 1", &[("tag", Type), ("!!str", Keyword), ("1", Constant)]),
        ("none: ~", &[("none", Type), ("~", Constant)]),
        ("date: 2026-12-26", &[("date", Type), ("2026-12-26", Constant)]),
        (
            "time: 2001-12-14 21:59:43.10 -5",
            &[("time", Type), ("2001-12-14 21:59:43.10 -5", Constant)],
        ),
    ];
    for name in ["a.yml", "CITATION.cff", "pixi.lock", ".clang-format"] {
        check("toml-json-yaml", name, lines);
    }
}

/// The lines after a fault, and those before it, keep their colors while the user types.
#[test]
fn a_fault_in_a_data_file_leaves_the_other_colors() {
    for (name, start, faults, rest) in [
        (
            "a.toml",
            "[a]\nb = 1\n",
            &["c", "c =", "c = \"", "c = { d = 1", "c.", "[c"][..],
            "\n[d]\ne = \"f\"\n[[g]]\nh = true # i\n",
        ),
        (
            "a.json",
            "{\n  \"a\": 1,\n",
            &["  \"", "  \"b", "  \"b\"", "  \"b\": {", "  b", "  \"b\": tr,"][..],
            "  \"d\": 1,\n  \"e\": { \"f\": \"g\" },\n  \"h\": true\n}\n",
        ),
        (
            "a.yaml",
            "a:\n  b: 1\n",
            &["  c", "  c: \"", "  c: [1", "  c: *", "  c: d: e", "  c: @", " c:", "  -", "  c: {"]
                [..],
            "  d:\n    - e: f\n      g: true # h\n",
        ),
    ] {
        let colors = |text: &str| colors_of(&plugin("toml-json-yaml"), name, text, Vec::new());
        let whole = colors(&format!("{start}{rest}"));
        let above = start.matches('\n').count();
        for fault in faults {
            let lines = colors(&format!("{start}{fault}\n{rest}"));
            assert_eq!(lines[..above], whole[..above], "{name} {fault}");
            // The line below the fault can belong to it.
            assert_eq!(lines[above + 2..], whole[above + 1..], "{name} {fault}");
        }
    }
}

#[test]
fn a_file_without_a_plugin_has_no_colors() {
    let lines = colors("a.txt", "fn main() {}", Vec::new());
    assert_eq!(lines, Vec::<Vec<Span>>::new());
}

#[test]
fn colors_after_changes_equal_those_of_the_finished_text() {
    let start = "fn a() {}\n\nstruct B;\nfn c() -> u8 { 1 }\n";
    let changes = [
        vec![Edit::new(0..0, "/* é\n")],
        vec![Edit::new(14..14, " */\n"), Edit::new(20..20, "pub ")],
        vec![Edit::new(0..3, "")],
        vec![Edit::new(2..9, "é\n\n"), Edit::new(12..12, "\"")],
    ];
    let changes = changes.map(|edits| Change::new(edits).unwrap()).to_vec();
    let mut text = Text::from(start);
    for change in &changes {
        change.apply(&mut text).unwrap();
    }
    let finished = colors("a.rs", &text.to_string(), Vec::new());
    assert_eq!(colors("a.rs", start, changes), finished);
}
