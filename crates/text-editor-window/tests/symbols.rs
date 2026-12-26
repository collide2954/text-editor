#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod session;

use session::Session;
use text_editor_protocol::{Answer, Call, FileId, Problem, Spot, Symbol};

const TEXT: &str = "struct A {\n    b: u8,\n}\nimpl A {\n    fn new() {}\n}\n";

fn symbol(
    (name, kind, container): (&str, &str, &str),
    path: &str,
    position: usize,
    line: usize,
) -> Symbol {
    let spot = Spot { path: path.into(), position };
    Symbol { name: name.into(), kind: kind.into(), container: container.into(), spot, line }
}

fn symbols(symbols: Vec<Symbol>) -> Answer {
    Answer::Symbols { root: "/work".into(), symbols }
}

fn outline() -> Answer {
    let own = |name, position, line| symbol(name, "/work/a.rs", position, line);
    symbols(vec![
        own(("A", "struct", ""), 7, 0),
        own(("b", "field", "A"), 15, 1),
        own(("impl A", "", ""), 24, 3),
        own(("new", "function", "impl A"), 40, 4),
    ])
}

/// The matches for `ne` in the project.
fn matches() -> Answer {
    symbols(vec![
        symbol(("new", "function", "A"), "/work/a.rs", 40, 4),
        symbol(("next", "", "m"), "/work/src/b.rs", 3, 1),
        symbol(("Lines", "struct", ""), "/other/c.rs", 0, 9),
    ])
}

fn session() -> Session {
    let mut session = Session::new();
    session.open(FileId(1), "/work/a.rs", TEXT);
    session
}

fn head(session: &Session) -> usize {
    session.editor.document().selections().primary().head
}

/// The rows of the pane, and the selected one.
fn list(session: &mut Session) -> (Vec<String>, usize) {
    let pane = session.editor.screen(30, 80).documentation.unwrap();
    let rows = pane.rows.iter().zip(&pane.details);
    let row = |(row, text): (&text_editor_window::Row, &String)| {
        format!("{} {text}", row.text()).trim_end().to_owned()
    };
    (rows.map(row).collect(), pane.chosen.unwrap())
}

/// The match that `RET` accepts with its description, and the number of all matches.
fn hint(session: &mut Session) -> Option<(String, usize)> {
    let hint = session.editor.screen(30, 80).hint?;
    Some((format!("{} {}", hint.rest, hint.about), hint.count))
}

/// The number and the query of the last search.
fn search(session: &Session) -> (u64, String) {
    let id = session.last(|call| matches!(call, Call::ProjectSymbols { .. }));
    let request = session.calls.iter().find(|request| request.id == id).unwrap();
    let Call::ProjectSymbols { file: FileId(1), query } = &request.call else { panic!() };
    (id, query.clone())
}

#[test]
fn the_symbols_of_a_file_are_listed_with_the_current_one_selected() {
    let mut session = session();
    session.press("down M-g i");
    assert_eq!(session.calls.last().unwrap().call, Call::Symbols { file: FileId(1) });
    session.answer(Ok(outline()));
    let rows = ["A struct", "b field in A", "impl A", "new function in impl A"];
    assert_eq!(list(&mut session), (rows.map(str::to_owned).to_vec(), 1));
    session.write("fun new");
    assert_eq!(list(&mut session).0, [rows[3]]);
    session.press("RET");
    assert_eq!(head(&session), 40);
    session.press("M-,");
    assert_eq!(head(&session), 11);
}

#[test]
fn a_file_without_symbols_gets_a_message() {
    let mut session = session();
    session.press("M-g i");
    session.answer(Ok(symbols(Vec::new())));
    assert_eq!(session.editor.message(), "No symbols found");
    session.press("M-g i");
    session.answer(Err(Problem::NoServer));
    assert_eq!(session.editor.message(), "No language server is ready for this file");
    session.press("M-g i");
    let call = session.last(|call| matches!(call, Call::Symbols { .. }));
    session.press("right");
    session.reply(call, Ok(outline()));
    assert!(session.editor.prompt().is_none());
}

#[test]
fn a_search_in_the_project_follows_the_input() {
    let mut session = session();
    session.press("C-x p s");
    assert_eq!((session.calls.len(), hint(&mut session)), (0, None));
    session.write("n");
    // Before the first response, it is unknown whether anything matches.
    assert_eq!(hint(&mut session), None);
    let (first, _) = search(&session);
    session.write("e");
    let (second, query) = search(&session);
    assert_eq!(query, "ne");
    session.reply(second, Ok(matches()));
    // A late response to an older request changes nothing.
    session.reply(first, Ok(symbols(Vec::new())));
    let new = "w function in A   a.rs:5".to_owned();
    assert_eq!(hint(&mut session), Some((new, 3)));

    session.press("TAB");
    let rows = [
        "new    function in A  a.rs:5",
        "next   in m           src/b.rs:2",
        "Lines  struct         /other/c.rs:10",
    ];
    let shown = rows.map(|row| row.split_whitespace().collect::<Vec<_>>().join(" "));
    let (list, chosen) = list(&mut session);
    let list: Vec<_> =
        list.iter().map(|row| row.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    assert_eq!((list, chosen), (shown.to_vec(), 0));

    session.press("C-n RET");
    let path = "/work/src/b.rs".to_owned();
    assert_eq!(session.calls.last().unwrap().call, Call::Open { path: path.clone() });
    assert!(session.editor.screen(30, 80).documentation.is_none());
    session.answer(Ok(Answer::Opened { file: FileId(2), path, text: "fn next() {}".into() }));
    assert_eq!((session.editor.name(), head(&session)), ("b.rs", 3));
    session.press("M-,");
    assert_eq!((session.editor.name(), head(&session)), ("a.rs", 0));
}

#[test]
fn earlier_results_stay_until_the_next_response() {
    let mut session = session();
    session.press("C-x p s");
    session.write("ne");
    session.reply(search(&session).0, Ok(matches()));
    session.write("t");
    assert_eq!(hint(&mut session).unwrap().1, 1);
    session.press("DEL");
    session.press("C-n");
    // The selected result stays selected, also in another order.
    let Answer::Symbols { root, symbols: mut found } = matches() else { panic!() };
    found.swap(0, 1);
    session.reply(search(&session).0, Ok(Answer::Symbols { root, symbols: found }));
    assert!(hint(&mut session).unwrap().0.starts_with("xt in m"));
    session.press("DEL DEL");
    let calls = session.calls.len();
    assert_eq!(hint(&mut session), None);
    session.press("RET");
    assert_eq!(session.calls.len(), calls);
    assert!(session.editor.prompt().is_none());
}

#[test]
fn enter_before_the_response_jumps_with_it() {
    let mut session = session();
    session.press("C-x p s");
    session.write("new");
    session.press("RET");
    assert!(session.editor.prompt().is_some());
    session.reply(search(&session).0, Ok(matches()));
    assert!(session.editor.prompt().is_none());
    assert_eq!(head(&session), 40);

    session.press("C-x p s");
    session.write("zz");
    session.press("RET");
    session.reply(search(&session).0, Ok(symbols(Vec::new())));
    assert_eq!(session.editor.message(), "No symbol matches zz");

    session.press("C-x p s");
    session.write("ne");
    session.press("RET DEL");
    session.reply(search(&session).0, Ok(matches()));
    assert!(session.editor.prompt().is_some());
}

#[test]
fn a_problem_of_a_search_is_shown_in_the_prompt() {
    let mut session = session();
    session.press("C-x p s");
    session.write("a");
    session.reply(search(&session).0, Err(Problem::NoServer));
    let reason = " No language server is ready for this file".to_owned();
    assert_eq!(hint(&mut session), Some((reason, 0)));
    let effects = session.editor.paste("b\nc");
    session.take(effects);
    assert_eq!(search(&session).1, "ab");
    session.reply(search(&session).0, Ok(symbols(Vec::new())));
    assert_eq!(hint(&mut session), Some((" ".to_owned(), 0)));
    session.press("C-g");
    assert_eq!(session.text(), TEXT);
}
