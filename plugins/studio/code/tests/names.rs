use wasm_plugin_studio::cells::{Change, Names, names};

fn list<'a>(names: impl IntoIterator<Item = &'a String>) -> String {
    names.into_iter().cloned().collect::<Vec<_>>().join(" ")
}

fn sets(code: &str) -> String {
    list(&names(code).sets)
}

fn uses(code: &str) -> String {
    list(&names(code).uses)
}

/// The names whose value changes in place, if they are not modules.
fn changes(code: &str) -> String {
    changed(code, |change| change.of_value)
}

fn changed(code: &str, is_wanted: impl Fn(&Change) -> bool) -> String {
    let names = names(code);
    list(names.changes.iter().filter(|(_, change)| is_wanted(change)).map(|(name, _)| name))
}

/// The names that a function or a class of a cell uses and changes when something calls it.
fn later(code: &str, name: &str) -> (String, String) {
    let effect = names(code).later.remove(name).unwrap_or_default();
    (list(&effect.uses), list(effect.changes.keys()))
}

#[test]
fn a_cell_uses_what_it_does_not_set_first() {
    assert_eq!((uses("b = a + 1\nb"), sets("b = a + 1\nb")), ("a".into(), "b".into()));
    assert_eq!(uses("print(b)\nb = 1"), "b print");
    assert_eq!((uses("a = a + 1"), sets("a = a + 1")), ("a".into(), "a".into()));
    assert_eq!((uses("a += b"), sets("a += b")), ("a b".into(), "a".into()));
}

#[test]
fn all_forms_that_give_a_name_a_value_count() {
    let code = "(a, [b, *c]) = 1, [2, 3]\nd: int = 4\nfor e in []: pass\nwith open('') as f: pass\n\
        (g := 5)\nh = i = 6\nimport j.k, l.m as n\nfrom o import p, q as r\ntype s = int\n";
    assert_eq!(sets(code), "a b c d e f g h i j n p r s");
    assert_eq!(list(&names(code).modules), "j n p r");
    assert_eq!(sets("a: int"), "");
    assert_eq!(
        sets("match 1:\n    case [a, *b]: pass\n    case {'c': 1, **d} as e: pass"),
        "a b d e"
    );
}

#[test]
fn an_import_of_everything_is_noted() {
    assert!(names("from numpy import *").has_star);
    assert!(!names("from numpy import array").has_star);
}

#[test]
fn a_name_from_only_one_branch_can_also_come_from_before() {
    assert_eq!(uses("if True:\n    a = 1\na"), "a");
    assert_eq!(uses("if True:\n    a = 1\nelse:\n    a = 2\na"), "");
    assert_eq!(uses("if True:\n    a = 1\nelif True:\n    a = 2\na"), "a");
    assert_eq!(uses("if True:\n    a = 1\nelse:\n    raise SystemExit\na"), "SystemExit");
    // Without a use, too, because the cell can leave the old value.
    assert_eq!(uses("if True:\n    a = 1"), "a");
    assert_eq!(uses("try:\n    a = 1\nexcept KeyError:\n    a = 2\na"), "KeyError");
    assert_eq!(uses("try:\n    a = 1\nexcept KeyError:\n    pass\na"), "KeyError a");
    assert_eq!(uses("match 1:\n    case 1: a = 1\n    case _: a = 2\na"), "");
    assert_eq!(uses("match 1:\n    case 1: a = 1\na"), "a");
}

#[test]
fn a_loop_counts_as_if_it_runs() {
    assert_eq!(uses("for a in [1]:\n    b = a\nb"), "");
    assert_eq!(uses("while True:\n    a = 1\na"), "");
}

#[test]
fn names_of_an_inner_scope_stay_there() {
    assert_eq!(
        (uses("[a for a in b if a]"), sets("[a for a in b if a]")),
        ("b".into(), String::new())
    );
    assert_eq!(uses("{a: c for a, b in d for c in b}"), "d");
    assert_eq!(uses("[a for a in a]"), "a");
    assert_eq!(uses("lambda a, b=c: a + b + d"), "c d");
    assert_eq!(sets("[b := a for a in c]"), "b");
    assert_eq!(uses("try:\n    pass\nexcept KeyError as error:\n    error"), "KeyError");
    assert_eq!(sets("try:\n    pass\nexcept KeyError as error:\n    error"), "");
}

#[test]
fn a_function_uses_its_names_when_it_runs() {
    let code = "def f(a, b=c):\n    d = a + e\n    g.append(d)\n    return d\n";
    assert_eq!((sets(code), uses(code)), ("f".into(), "c".into()));
    assert_eq!(later(code, "f"), ("e g".into(), "g".into()));
    assert_eq!(uses(&format!("{code}f(1)")), "c e g");
    assert_eq!(uses(&format!("e = 1\n{code}f(1)")), "c g");
    assert_eq!(changes(&format!("{code}f(1)")), "g");
}

#[test]
fn a_function_can_set_a_name_of_the_cell() {
    let code = "def f():\n    global a\n    a = 1\n";
    assert_eq!(later(code, "f").1, "a");
    let inner = "def f():\n    a = 1\n    def g():\n        nonlocal a\n        a = b\n    g()\n";
    assert_eq!(later(inner, "f"), ("b".into(), String::new()));
}

#[test]
fn a_function_with_a_decorator_can_run_at_once() {
    assert_eq!(uses("@a\ndef f():\n    b"), "a b");
}

#[test]
fn functions_that_call_each_other_come_to_an_end() {
    let code = "def f():\n    g()\n    a\ndef g():\n    f()\n    b\nf()";
    assert_eq!(uses(code), "a b");
}

#[test]
fn a_class_runs_its_body_at_once_and_its_methods_later() {
    let code = "class C(A):\n    b = c\n    d = b\n    def f(self):\n        return b + e\n";
    assert_eq!((sets(code), uses(code)), ("C".into(), "A c".into()));
    assert_eq!(later(code, "C").0, "b e");
    assert_eq!(uses(&format!("{code}C()")), "A b c e");
}

#[test]
fn a_part_of_a_value_can_change() {
    for code in ["a['b'] = 1", "a.b = 1", "a.loc[0, 'b'] += 1", "del a['b']", "a[0].b.c = 1"] {
        assert_eq!((changes(code), uses(code)), ("a".into(), "a".into()), "{code}");
        assert_eq!(sets(code), "", "{code}");
    }
    assert_eq!(changes("a = {}\na['b'] = 1"), "");
    assert_eq!(changes("f(a)[0] = 1"), "");
}

#[test]
fn a_method_whose_result_is_lost_can_change_its_value() {
    assert_eq!(changes("a.append(1)\nb"), "a");
    assert_eq!(changes("for b in [1]:\n    a.append(b)"), "a");
    assert_eq!(changes("a.b.sort().c()\nb"), "a");
    assert_eq!(changes("a.plot();"), "a");
    assert_eq!(changes("a.drop('b', inplace=True)"), "a");
    // The last line shows its value, as in a.head().
    assert_eq!(changes("a.head()"), "");
    assert_eq!(changes("a.head()  # The first; lines"), "");
    assert_eq!(changes("b = a.head()\nprint(a)\nb"), "");
}

#[test]
fn some_methods_change_their_value_everywhere() {
    for code in [
        "a.fit(b[:10])",
        "a.append(3)",
        "b = a.pop(0)",
        "b = a.fit(c, epochs=3).history",
        "print(a.b[0].setdefault(c, 1))",
        "[a.append(b) for b in c]",
        "a.sort()",
        "a.sort(key=len)",
        "a.add(1)",
        "a.update_layout(title='b')",
        "await a.append(1)",
        "%time a.fit(b)",
    ] {
        assert_eq!(changes(code), "a", "{code}");
    }
    // Other libraries return a new value from a method with the same name.
    for code in [
        "a.sort('b')",
        "b = a.add(1)",
        "b = a.columns.insert(0, 'c')",
        "a.copy().append(1)",
        "f(a).append(1)",
        "a.set_index('b')",
        "a.describe()",
        "a = []\na.append(1)",
    ] {
        assert_eq!(changes(code), "", "{code}");
    }
}

#[test]
fn a_change_that_adds_up_is_noted() {
    let adding = |code| changed(code, |change| change.adds_up);
    for code in
        ["a.b += 1", "a['b'] *= 2", "a.append(1)", "a.append(1)\nb", "b = a.pop()", "del a[0]"]
    {
        assert_eq!(adding(code), "a", "{code}");
    }
    for code in
        ["a.b = 1", "a['b'] = a['c'] * 2", "a.fit(b)", "a.sort()", "a.plot();", "a.update(b)"]
    {
        assert_eq!((adding(code), changes(code)), (String::new(), "a".into()), "{code}");
    }
    let code = |line| format!("def f():\n    global a\n    {line}\nf()");
    assert_eq!((adding(&code("a += 1")), adding(&code("a = 1"))), ("a".into(), String::new()));
}

#[test]
fn a_setting_changes_a_module() {
    let settings = |code| changed(code, |change| change.of_module);
    for code in [
        "a.random.seed(2)",
        "a.rcParams['figure.dpi'] = 2",
        "a.rcParams.update({'figure.dpi': 2})",
        "a.options.b = 1",
        "a.set_option('b', 1)",
        "b = a.set_theme()",
        "a.style.use('b')",
        "a.path.append('b')",
    ] {
        assert_eq!(settings(code), "a", "{code}");
    }
    for code in [
        "a.random.default_rng(2)",
        "a.append(b, 1)",
        "a.show()\nb",
        "a.sort(b)",
        "b = a.norm.fit(c)",
    ] {
        assert_eq!(settings(code), "", "{code}");
    }
}

#[test]
fn a_deleted_name_is_gone() {
    assert_eq!((sets("a = 1\ndel a"), uses("a = 1\ndel a")), ("a".into(), String::new()));
    for code in ["del a", "a = a + 1\ndel a"] {
        assert_eq!(
            (sets(code), uses(code), changes(code)),
            ("a".into(), "a".into(), String::new())
        );
    }
}

#[test]
fn commands_of_ipython_are_not_names() {
    assert_eq!(uses("%matplotlib inline\n!ls a\na = b\nc?"), "b");
    assert_eq!((uses("%time a = b"), sets("%time a = b")), ("b".into(), "a".into()));
    assert_eq!((uses("%%time\na = b"), sets("%%time\na = b")), ("b".into(), "a".into()));
    assert_eq!(sets("#| label: one\n\n%%capture out\na = 1"), "a out");
    assert_eq!(names("%%bash\na = $b"), Names::default());
}

#[test]
fn commands_of_ipython_use_the_names_in_their_text() {
    assert_eq!(uses("!wc -l {name} $other.path 'a b' $$no {{no}} ${no $1 $"), "name other");
    assert_eq!(
        (uses("a = !seq {n + m:>4} | awk '{print $1}'"), sets("a = !seq {n}")),
        ("m n".into(), "a".into())
    );
    assert_eq!(uses("%env LIMIT={limit!r}"), "limit");
    assert_eq!(uses("files = %sx ls $folder"), "folder");
    assert_eq!(uses("%%bash -s \"$n\" {m}\necho $no {no}"), "m n");
    assert_eq!(sets("%%bash --out lines --bg --err=errors\nls"), "errors lines");
}

#[test]
fn a_magic_that_measures_time_uses_the_names_of_its_code() {
    for code in [
        "%timeit f(n)",
        "%timeit -n 10 -r3 -qo f(n)",
        "%%timeit\nf(n)",
        "%%timeit -n 1 a = n\nf(a)",
        "%time f(n)",
        "%time --no-raise-error f(n)",
        "%prun -s cumtime -l 5 f(n)",
        "%%prun\nf(n)",
        "b = %timeit -o f(n)",
        "%time b = !f {f(n)}",
    ] {
        assert_eq!(uses(code), "f n", "{code}");
    }
    // The code of timeit has its own scope.
    assert_eq!((sets("%timeit a = b"), sets("%%timeit\na = b")), (String::new(), String::new()));
    assert_eq!(sets("%timeit -n 1 -v times f()"), "times");
    assert_eq!(changes("%timeit a[0] = 1"), "a");
    assert_eq!(uses("%time -a"), "a");
}

#[test]
fn texts_with_values_use_names() {
    assert_eq!(uses("f'{a:>{b}} {c!r}'"), "a b c");
}

#[test]
fn code_that_is_not_complete_still_has_names() {
    assert_eq!(sets("a = 1\nb = (\n"), "a b");
    assert_eq!(uses("a = b +\nc = d"), "b d");
    assert_eq!(names(""), Names::default());
}

#[test]
fn all_names_of_one_cell_are_there() {
    let code =
        "import numpy as np\nfig, ax = plt.subplots()\nax.plot(np.mean(df['a']))\nplt.show()\n";
    let found = names(code);
    assert_eq!(list(&found.sets), "ax fig np");
    assert_eq!(list(&found.uses), "df plt");
    assert!(found.changes.is_empty());
}
