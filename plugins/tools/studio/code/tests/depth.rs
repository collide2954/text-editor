//! Code of any depth must not overflow the stack, because this would end the whole host.

use std::thread;

use wasm_plugin_studio::cells::{Book, Format, Names, STACK, expressions, names, parameter};

/// Nests code with some levels. The parser recurses for each form, or its tree is deep.
fn nested(levels: usize) -> Vec<String> {
    let around = |start: &str, end: &str| start.repeat(levels) + "a" + &end.repeat(levels);
    let blocks = |line: &str| {
        // More blocks would only need much time, because the text grows with the square.
        let levels = levels.min(2000);
        let lines = (0..levels).map(|level| format!("{}{line}\n", " ".repeat(level)));
        lines.collect::<String>() + &" ".repeat(levels) + "a"
    };
    let prefixes =
        ["not ", "-", "~", "await ", "lambda: ", "a ** ", "a if b else ", "a + ", "*", "yield "];
    let suffixes = [".a", "()", "[0]", "\n.a", " if a else a"];
    let pairs = [
        ("(", ")"),
        ("[", "]"),
        ("{a: ", "}"),
        ("f(", ")"),
        ("a[", "]"),
        ("(yield ", ")"),
        ("(a := ", ")"),
        ("[a for a in ", "]"),
        ("f'{", "}'"),
        ("t'{", "}'"),
        ("[)", ""),
        ("(]", ""),
        ("[", ""),
        ("%time ", ""),
    ];
    let mut codes: Vec<_> = prefixes.iter().map(|prefix| around(prefix, "")).collect();
    codes.extend(suffixes.iter().map(|suffix| around("", suffix)));
    codes.extend(pairs.iter().map(|(start, end)| around(start, end)));
    codes.extend(["if a:", "def f():", "class A:", "try:"].map(blocks));
    codes.push(format!("f'{}{}'", "{a:".repeat(levels), "}".repeat(levels)));
    codes.push(format!("match a:\n case {}: a", around("[", "]")));
    codes.push(format!("match a:\n case {}: a", around("A(", ")")));
    codes
}

#[test]
fn deep_code_fits_into_the_stack() {
    // A fourth is left for other computers and for the functions around it.
    let thread = thread::Builder::new().stack_size(STACK / 4);
    let check = || {
        for levels in [300, 499, 999, 100_000] {
            for code in nested(levels) {
                names(&code);
                parameter(&code, 0);
                expressions(&code);
            }
        }
        let code = "(".repeat(100_000);
        let mut book = Book::new(Format::Script, &format!("# %%\na = 1\n# %%\n{code}\n"));
        let ids: Vec<_> = book.cells().map(|(id, _)| id).collect();
        book.run_with(ids[0], code.clone());
        assert_eq!(book.dependents(ids[0], &code).cells, [ids[0]]);
    };
    thread.spawn(check).unwrap().join().unwrap();
}

#[test]
fn only_very_deep_code_has_no_names() {
    let long = "a = b.c\n".repeat(20_000) + "d = [" + &"-1, ".repeat(100_000) + "]\n";
    assert_eq!(names(&long).sets.len(), 2);
    let deep = |levels| "[".repeat(levels) + "b" + &"]".repeat(levels);
    assert_eq!(names(&deep(500)).uses.len(), 1);
    assert_eq!(names(&deep(5000)), Names::default());
    let sum = "b + ".repeat(900) + "b";
    assert!(parameter(&format!("a = {sum}"), 0).is_some() && expressions(&sum).is_some());
}
