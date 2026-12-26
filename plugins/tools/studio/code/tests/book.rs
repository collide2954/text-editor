use wasm_plugin_studio::cells::{Book, CellId, Format, Status};

/// A script with one cell for each text.
fn script(cells: &[&str]) -> String {
    cells.iter().flat_map(|code| ["# %%\n", code, "\n"]).collect()
}

fn book(cells: &[&str]) -> Book {
    Book::new(Format::Script, &script(cells))
}

fn ids(book: &Book) -> Vec<CellId> {
    book.cells().map(|(id, _)| id).collect()
}

/// Runs cells by their place in the file.
fn run(book: &mut Book, cells: &[usize]) {
    let ids = ids(book);
    for &cell in cells {
        book.run(ids[cell]);
    }
}

/// A letter for each cell: new, fresh, failed or old.
fn state(book: &Book) -> String {
    let letter = |(_, status)| match status {
        Status::New => 'n',
        Status::Fresh => 'f',
        Status::Failed => 'x',
        Status::Old => 'o',
    };
    book.statuses().map(letter).collect()
}

/// The places of the cells that have to run, in their order.
fn due(book: &Book) -> Vec<usize> {
    let ids = ids(book);
    let place = |due: CellId| ids.iter().position(|id| *id == due).unwrap_or(usize::MAX);
    book.due().into_iter().map(place).collect()
}

#[test]
fn a_changed_cell_makes_the_cells_below_that_use_it_old() {
    let mut book = book(&["a = 1", "b = a", "c = 3", "b"]);
    assert_eq!(state(&book), "nnnn");
    run(&mut book, &[0, 1, 2, 3]);
    assert_eq!((state(&book), due(&book)), ("ffff".into(), vec![]));
    book.update(&script(&["a = 2", "b = a", "c = 3", "b"]));
    assert_eq!((state(&book), due(&book)), ("oofo".into(), vec![0, 1, 3]));
    run(&mut book, &[0]);
    assert_eq!((state(&book), due(&book)), ("fofo".into(), vec![1, 3]));
    run(&mut book, &[1, 3]);
    assert_eq!(state(&book), "ffff");
}

#[test]
fn a_change_that_is_taken_back_makes_nothing_old() {
    let mut book = book(&["a = 1", "a"]);
    run(&mut book, &[0, 1]);
    book.update(&script(&["a = 12", "a"]));
    book.update(&script(&["a = 1", "a"]));
    assert_eq!(state(&book), "ff");
}

#[test]
fn a_cell_uses_only_what_is_above_it() {
    let mut book = book(&["a", "a = 1"]);
    run(&mut book, &[1, 0]);
    // A render has no value for it there.
    assert_eq!(state(&book), "of");
}

#[test]
fn cells_that_run_in_another_order_give_old_results() {
    let mut book = book(&["a = 1", "a", "a = 2", "a"]);
    run(&mut book, &[0, 1, 2, 3]);
    assert_eq!(state(&book), "ffff");
    // Now it sees the value from below.
    run(&mut book, &[1]);
    assert_eq!(state(&book), "foff");
    // The first value has to come back before that, and the second one after it.
    assert_eq!(due(&book), [0, 1]);
    run(&mut book, &[0, 1]);
    assert_eq!(state(&book), "ffff");
    book.update(&script(&["a = 1", "a", "a = 2", "a + 1"]));
    assert_eq!(due(&book), [2, 3]);
}

#[test]
fn a_new_cell_between_others_can_make_them_old() {
    let mut book = book(&["a = 1", "a"]);
    run(&mut book, &[0, 1]);
    book.update(&script(&["a = 1", "a = 2", "a"]));
    assert_eq!((state(&book), due(&book)), ("fno".into(), vec![1, 2]));
    book.update(&script(&["a = 1", "b = 2", "a"]));
    assert_eq!(state(&book), "fnf");
}

#[test]
fn a_deleted_cell_makes_the_cells_that_used_it_old() {
    let mut book = book(&["a = 1", "a = 2", "a"]);
    run(&mut book, &[0, 1, 2]);
    book.update(&script(&["a = 1", "a"]));
    assert_eq!((state(&book), due(&book)), ("fo".into(), vec![0, 1]));
}

#[test]
fn cells_keep_their_results_when_the_text_around_them_changes() {
    let mut book = book(&["a = 1", "a"]);
    run(&mut book, &[0, 1]);
    let before = ids(&book);
    book.update(&script(&["b = 1", "a = 1", "c = 1", "a"]));
    let after = ids(&book);
    assert_eq!((after[1], after[3]), (before[0], before[1]));
    assert_eq!(state(&book), "nfnf");
}

#[test]
fn a_cell_that_was_away_for_a_moment_comes_back_with_its_result() {
    let text = |new: &str| format!("```{{python}}\na = 1\n```\n{new}\n```{{python}}\na\n```\n");
    let mut book = Book::new(Format::Quarto, &text(""));
    run(&mut book, &[0, 1]);
    let before = ids(&book);
    // The fence of a new cell takes the text below it until it has an end.
    for new in ["```", "```{python}", "```{python}\nb = 1"] {
        book.update(&text(new));
        assert!(!ids(&book).contains(&before[1]), "{new}");
    }
    book.update(&text("```{python}\nb = 1\n```"));
    assert_eq!(state(&book), "fnf");
    let after = ids(&book);
    assert_eq!((after[0], after[2]), (before[0], before[1]));
}

#[test]
fn a_function_brings_the_names_that_it_uses_later() {
    let cells = ["def f():\n    return a", "a = 1", "f()"];
    let mut book = book(&cells);
    run(&mut book, &[0, 1, 2]);
    assert_eq!(state(&book), "fff");
    book.update(&script(&[cells[0], "a = 2", cells[2]]));
    assert_eq!((state(&book), due(&book)), ("foo".into(), vec![1, 2]));
}

#[test]
fn a_function_that_changes_a_value_changes_it_where_it_is_called() {
    let cells = ["b = []\ndef f():\n    b.append(1)", "f()", "b", "c = 1"];
    let mut book = book(&cells);
    run(&mut book, &[0, 1, 2, 3]);
    book.update(&script(&[cells[0], "f(); f()", cells[2], cells[3]]));
    assert_eq!(state(&book), "foof");
}

#[test]
fn a_changed_part_of_a_value_counts_as_a_new_one() {
    let mut book = book(&["a = {}", "a['b'] = 1", "a"]);
    run(&mut book, &[0, 1, 2]);
    book.update(&script(&["a = {}", "a['b'] = 2", "a"]));
    assert_eq!(state(&book), "foo");
}

#[test]
fn a_cell_that_changes_a_part_of_a_value_can_run_twice() {
    let mut book = book(&["a = {}", "a['b'] = 1", "a"]);
    run(&mut book, &[0, 1, 2, 1]);
    assert_eq!((state(&book), due(&book)), ("ffo".into(), vec![2]));
}

#[test]
fn a_change_that_adds_up_needs_a_new_value_for_each_run() {
    for code in ["a.append(1)\na", "a[0] += 1", "b = a.pop()"] {
        let mut book = book(&["a = [5]", code, "a"]);
        run(&mut book, &[0, 1, 2]);
        assert_eq!(state(&book), "fff", "{code}");
        run(&mut book, &[1]);
        assert_eq!((state(&book), due(&book)), ("foo".into(), vec![0, 1, 2]), "{code}");
        run(&mut book, &[0, 1, 2]);
        assert_eq!(state(&book), "fff", "{code}");
    }
}

#[test]
fn a_method_on_the_last_line_can_change_its_value() {
    let mut book = book(&["m = M()", "m.fit(x[:10])", "m.score(y)", "m.b"]);
    run(&mut book, &[0, 1, 2, 3]);
    book.update(&script(&["m = M()", "m.fit(x)", "m.score(y)", "m.b"]));
    assert_eq!(state(&book), "fooo");
    book.update(&script(&["m = M()", "m.fit(x[:10])", "m.head()", "m.score(y)", "m.b"]));
    assert_eq!(state(&book), "ffnff");
}

#[test]
fn a_setting_of_a_module_changes_what_uses_it() {
    for code in ["a.random.seed(1)", "a.options.b = 1", "def f():\n    a.set_c(1)\nf()"] {
        let mut book = book(&["import a", code, "a.d()", "e = 1"]);
        run(&mut book, &[0, 1, 2, 3]);
        assert_eq!(state(&book), "ffff");
        let other = code.replace('1', "2");
        book.update(&script(&["import a", &other, "a.d()", "e = 1"]));
        assert_eq!((state(&book), due(&book)), ("foof".into(), vec![1, 2]), "{code}");
        // A new import does not reset the module, so it is not necessary.
        run(&mut book, &[1, 2, 1]);
        assert_eq!(due(&book), [2]);
    }
}

#[test]
fn a_part_that_older_code_changed_is_still_there() {
    let mut book = book(&["a = {}", "a['b'] = 1"]);
    run(&mut book, &[0, 1]);
    for code in ["a['c'] = 1", "a"] {
        book.update(&script(&["a = {}", code]));
        run(&mut book, &[1, 1]);
        assert_eq!((state(&book), due(&book)), ("fo".into(), vec![0, 1]), "{code}");
    }
    run(&mut book, &[0, 1]);
    assert_eq!(state(&book), "ff");
}

#[test]
fn a_cell_that_makes_a_value_from_the_old_one_needs_the_cell_before() {
    let mut book = book(&["a = 1", "a = a + 1", "a"]);
    run(&mut book, &[0, 1, 2]);
    assert_eq!(state(&book), "fff");
    run(&mut book, &[1]);
    assert_eq!((state(&book), due(&book)), ("foo".into(), vec![0, 1, 2]));
}

#[test]
fn a_cell_that_deletes_a_name_cannot_run_twice() {
    let mut book = book(&["a = 1", "del a"]);
    run(&mut book, &[0, 1, 1]);
    assert_eq!((state(&book), due(&book)), ("fo".into(), vec![0, 1]));
}

#[test]
fn a_call_in_a_module_does_not_change_it() {
    let mut book = book(&["import a", "a.show()\nb = 1", "a.show()\nc = 1"]);
    run(&mut book, &[0, 1, 2]);
    book.update(&script(&["import a", "a.show()\nb = 2", "a.show()\nc = 1"]));
    assert_eq!(state(&book), "fof");
}

#[test]
fn names_from_an_import_of_everything_depend_on_it() {
    let mut book = book(&["from a import *", "b = c", "b"]);
    run(&mut book, &[0, 1, 2]);
    book.update(&script(&["from d import *", "b = c", "b"]));
    assert_eq!(state(&book), "ooo");
}

#[test]
fn a_new_python_makes_all_results_old() {
    let mut book = book(&["a = 1", "a", "b = 1"]);
    run(&mut book, &[0, 1]);
    book.restart();
    assert_eq!((state(&book), due(&book)), ("oon".into(), vec![0, 1, 2]));
    run(&mut book, &[0, 1, 2]);
    assert_eq!(state(&book), "fff");
}

#[test]
fn a_name_of_a_deleted_cell_does_not_make_a_result_fresh() {
    let mut book = book(&["a = 1", "a"]);
    run(&mut book, &[0, 1]);
    book.update(&script(&["a"]));
    // Python still knows the name, but a render does not.
    run(&mut book, &[0]);
    assert_eq!(state(&book), "o");
}

#[test]
fn a_cell_that_a_render_leaves_out_gives_nothing_to_others() {
    let cells = ["a = 1", "#| eval: false\na = 2", "a"];
    let mut book = book(&cells);
    assert_eq!(due(&book), [0, 2]);
    run(&mut book, &[0, 2]);
    assert_eq!(state(&book), "fnf");
    run(&mut book, &[1, 2]);
    assert_eq!((state(&book), due(&book)), ("ffo".into(), vec![0, 2]));
}

#[test]
fn a_line_belongs_to_one_cell() {
    let book = Book::new(Format::Quarto, "Text\n```{python}\na\n```\nText\n");
    let found: Vec<_> = (0..6).map(|line| book.at(line).is_some()).collect();
    assert_eq!(found, [false, true, true, true, false, false]);
}

#[test]
fn a_cell_that_failed_is_due_and_so_is_what_needs_it() {
    let mut book = book(&["a = 1", "b = a", "c = 1"]);
    run(&mut book, &[0, 1, 2, 0]);
    let first = ids(&book)[0];
    book.fail(first);
    assert_eq!((state(&book), due(&book)), ("xof".into(), vec![0, 1]));
    run(&mut book, &[0, 1]);
    assert_eq!((state(&book), due(&book)), ("fff".into(), vec![]));
}

#[test]
fn a_cell_can_fail_while_it_is_away() {
    let mut book = book(&["a = 1", "b = 1"]);
    run(&mut book, &[0, 1]);
    let first = ids(&book)[0];
    book.update(&script(&["b = 1"]));
    book.fail(first);
    book.update(&script(&["a = 1", "b = 1"]));
    assert_eq!(state(&book), "xf");
    book.update(&script(&["a = 2", "b = 1"]));
    assert_eq!(state(&book), "of");
}

#[test]
fn code_outside_of_the_text_can_replace_a_value() {
    let mut book = book(&["a = 1", "a", "b = 2"]);
    run(&mut book, &[0, 1, 2]);
    book.run_outside("a = 5");
    // The result is the one of a render, but the next run of the cell needs the value of the text.
    assert_eq!((state(&book), due(&book)), ("fff".into(), vec![]));
    book.update(&script(&["a = 1", "a + 1", "b = 2"]));
    assert_eq!((state(&book), due(&book)), ("fof".into(), vec![0, 1]));
}

#[test]
fn a_value_that_changes_in_place_is_new_for_each_comparison() {
    let book =
        book(&["total = []\nc = 1", "limit = 30", "total.append(limit)\ntotal", "c", "total"]);
    let all = ids(&book);
    let found = book.dependents(all[1], "limit = 10");
    // The first cell runs again, so everything that uses it has to run, too.
    assert_eq!(found.cells, all);
    assert_eq!(found.affected, [all[1], all[2], all[4]]);
    let book = Book::new(Format::Script, &script(&["a = {}", "limit = 30", "a['b'] = limit"]));
    let all = ids(&book);
    assert_eq!(book.dependents(all[1], "limit = 10").cells, all);
}

#[test]
fn another_value_makes_the_cells_that_use_it_old() {
    let texts = ["a = 1", "b = a", "c = 3", "b", "c = 4"];
    let mut book = book(&texts);
    let all = ids(&book);
    assert_eq!(book.dependents(all[0], "a = 2").cells, [all[0], all[1], all[3]]);
    assert_eq!(book.dependents(all[2], "c = 5").cells, [all[2]]);
    run(&mut book, &[0, 1, 2, 3, 4]);
    book.run_with(all[0], "a = 2".into());
    run(&mut book, &[1, 3]);
    assert_eq!((state(&book), due(&book)), ("oofof".into(), vec![0, 1, 3]));
    run(&mut book, &[0, 1, 3]);
    assert_eq!((state(&book), due(&book)), ("fffff".into(), vec![]));
}
