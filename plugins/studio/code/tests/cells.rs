use wasm_plugin_studio::cells::{Cell, Format, cells, runnable};

fn quarto(text: &str) -> Vec<Cell> {
    cells(Format::Quarto, text)
}

fn script(text: &str) -> Vec<Cell> {
    cells(Format::Script, text)
}

fn codes(cells: &[Cell]) -> Vec<&str> {
    cells.iter().map(|cell| cell.code.as_str()).collect()
}

#[test]
fn a_format_follows_from_the_end_of_a_name() {
    assert_eq!(Format::of("/a/report.qmd"), Some(Format::Quarto));
    assert_eq!(Format::of("script.py"), Some(Format::Script));
    for name in ["main.rs", "qmd", ".py", ""] {
        assert_eq!(Format::of(name), None, "{name}");
    }
}

#[test]
fn a_document_has_the_cells_between_its_fences() {
    let text = "---\ntitle: One\n---\n\nText\n\n```{python}\na = 1\na\n```\n\n```{python}\n```\n";
    let found = quarto(text);
    assert_eq!(codes(&found), ["a = 1\na\n", ""]);
    assert_eq!((found[0].lines.clone(), found[0].first), (6..10, 7));
    assert_eq!((found[1].lines.clone(), found[1].first), (11..13, 12));
}

#[test]
fn only_python_that_runs_is_a_cell() {
    let shown =
        "```python\na\n```\n\n```{.python}\nb\n```\n\n```{r}\nc\n```\n\n```{{python}}\nd\n```\n";
    assert_eq!(quarto(shown), []);
    let nested = "````\n```{python}\na\n```\n````\n\n```{python}\nb\n```\n";
    assert_eq!(codes(&quarto(nested)), ["b\n"]);
}

#[test]
fn a_fence_ends_a_cell_only_with_the_same_length() {
    let text = "````{python}\na = '''\n```\n'''\n````\n";
    assert_eq!(codes(&quarto(text)), ["a = '''\n```\n'''\n"]);
}

#[test]
fn a_cell_without_an_end_is_not_a_cell_yet() {
    assert_eq!(quarto("```{python}\na = 1\n"), []);
}

#[test]
fn the_head_of_a_document_has_no_cells() {
    let text = "---\ntitle: |\n  ```{python}\n---\n\n```{python}\na\n```\n";
    assert_eq!(codes(&quarto(text)), ["a\n"]);
    let with_rule = "One\n\n---\n\n```{python}\na\n```\n\n---\n\n```{python}\nb\n```\n";
    assert_eq!(codes(&quarto(with_rule)), ["a\n", "b\n"]);
}

#[test]
fn a_cell_in_a_list_loses_its_indentation() {
    let text = "- One\n\n  ```{python}\n  if a:\n      b\n\n  c\n  ```\n";
    let found = quarto(text);
    assert_eq!(codes(&found), ["if a:\n    b\n\nc\n"]);
    assert_eq!(found[0].lines, 2..8);
}

#[test]
fn options_name_a_cell_and_turn_it_off() {
    let text = "```{python}\n#| label: fig-one\n#| eval: false\na\n```\n\n```{python, echo=FALSE}\n#| label: \"two\"\nb\n#| eval: false\n```\n";
    let found = quarto(text);
    assert_eq!(found[0].name.as_deref(), Some("fig-one"));
    assert!(!found[0].is_on);
    assert_eq!(found[1].name.as_deref(), Some("two"));
    assert!(found[1].is_on);
}

#[test]
fn a_script_has_a_cell_after_each_marker() {
    let text =
        "# %% Read the data\na = 1\n\n#%%\nb = 2\n# %% [markdown]\n# Text\n# %% [raw]\n# %%\nc\n";
    let found = script(text);
    assert_eq!(codes(&found), ["a = 1\n\n", "b = 2\n", "c\n"]);
    assert_eq!(found[0].name.as_deref(), Some("Read the data"));
    assert_eq!(found[1].name, None);
    let lines: Vec<_> = found.iter().map(|cell| (cell.lines.clone(), cell.first)).collect();
    assert_eq!(lines, [(0..3, 1), (3..5, 4), (8..11, 9)]);
}

#[test]
fn code_before_the_first_marker_is_a_cell_too() {
    let found = script("#!/usr/bin/env python\n\nimport os\n# %%\na\n");
    assert_eq!(codes(&found), ["#!/usr/bin/env python\n\nimport os\n", "a\n"]);
    assert_eq!((found[0].lines.clone(), found[0].first), (0..3, 0));
    assert_eq!(codes(&script("# Only a comment\n\n# %%\na\n")), ["a\n"]);
}

#[test]
fn a_script_without_markers_has_no_cells() {
    assert_eq!(script("import os\nos.name\n"), []);
    assert_eq!(script("x = 1  # %%\n"), []);
}

#[test]
fn line_ends_of_windows_do_not_matter() {
    let found = quarto("```{python}\r\na = 1\r\n```\r\n");
    assert_eq!(codes(&found), ["a = 1\n"]);
    let last = found.last().unwrap();
    assert_eq!(last.lines, 0..3);
}

#[test]
fn a_magic_is_the_first_line_of_the_code_that_runs() {
    let code = "\n#| label: a\n\n%%time\nb\nc\n";
    let ready = runnable(code);
    assert_eq!(ready, "%%time\n#\n#\n#\n#\nb\nc\n");
    // The line numbers of an error count from the line after the magic.
    let line = |code: &str| code.lines().position(|line| line == "b");
    assert_eq!(line(ready.split_once('\n').unwrap().1), line(code));
    // Another language can have other comments.
    assert_eq!(runnable("#| label: a\n%%html\n<p>\n"), "%%html\n<p>\n");
    for code in ["%%time\nb\n", "#| label: a\nb\n%%time\n", "# a\n%%time\n", "#| label: a", ""] {
        assert_eq!(runnable(code), code);
    }
}
