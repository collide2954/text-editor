#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use text_editor_plugin::KeysFile;
use text_editor_plugin::keys::{Cursor, Goal, Moves, Name, Operator, Start, Step, Target};
use text_editor_text::{Movement, Object, Size};

const TABLE: &str = r#"[start]
file = "base"
prompt = "write"
view = "base"
input = "write"
selection = "select"
target = "wait"

[mode.base]
tag = "[B]"
cursor = "block"
counts = true
keys = ["base", "goals"]

[mode.write]
tag = "[W]"
types = true
view = "base"
keys = ["write"]

[mode.select]
tag = "[S]"
moves = "characters"
keys = ["leave"]
after = ["goals"]

[mode.wait]
tag = "[O]"

[names]
w = "save"

[set.goals]
"w" = "go word"
"f CHAR" = "go find"

[set.base]
"i" = "mode write"
"s" = "mode select"
"d" = "delete"
"D" = "delete line-end"
"c" = ["change in wait", "mode write"]
"a" = "select around-tag"
"u" = "undo"
"x" = "once write"

[set.write]
"ESC" = ["go left", "mode base"]

[set.leave]
"ESC" = "mode base"
"#;

fn read() -> KeysFile {
    KeysFile::read(TABLE).unwrap()
}

/// Returns the line with this part of the table, counted from 1.
fn line(part: &str) -> usize {
    TABLE[..TABLE.find(part).unwrap()].matches('\n').count() + 1
}

/// Returns the message about the table with a part of it replaced.
fn refusal(old: &str, new: &str) -> String {
    assert!(TABLE.contains(old), "{old}");
    KeysFile::read(&TABLE.replacen(old, new, 1)).unwrap_err()
}

#[test]
fn a_table_has_modes_with_keys() {
    let file = read();
    let names: Vec<_> = file.modes.iter().map(|mode| mode.name.as_str()).collect();
    assert_eq!(names, ["base", "select", "wait", "write"]);
    let start = Start { file: 0, prompt: 3, view: 0, input: 3, selection: 1, target: 2 };
    assert_eq!(file.start, start);
    let [base, select, wait, write] = file.modes.as_slice() else { unreachable!() };
    assert_eq!((base.tag.as_str(), base.cursor, base.counts), ("[B]", Cursor::Block, true));
    assert_eq!((write.types, write.replaces, write.cursor), (true, false, Cursor::Bar));
    assert_eq!((select.moves, select.after.len()), (Moves::Characters, 2));
    assert_eq!((write.view, write.prompt), (Some(0), None));
    let name = Name { name: "w".into(), command: "save".into(), line: line("w = \"save") };
    assert_eq!(file.names, [name]);
    assert!(wait.keys.is_empty() && file.is_target(2) && !file.is_target(0));
}

#[test]
fn each_key_has_its_steps_and_its_line() {
    let file = read();
    let find = |keys: &str| file.modes[0].keys.iter().find(|own| own.keys == keys).unwrap();
    let word = Goal::Text(Movement::Word(Size::Short));
    let line_end = Target::Go(Goal::Text(Movement::LineEnd));
    let tag = Target::Object { object: Object::Tag, is_around: true };
    for (keys, steps) in [
        ("w", vec![Step::Go(word)]),
        ("f CHAR", vec![Step::Go(Goal::Find { is_forward: true, is_before: false })]),
        ("i", vec![Step::Mode(3)]),
        ("d", vec![Step::Operate(Operator::Delete, None, None)]),
        ("D", vec![Step::Operate(Operator::Delete, Some(line_end), None)]),
        ("c", vec![Step::Operate(Operator::Change, None, Some(2)), Step::Mode(3)]),
        ("a", vec![Step::Select(tag)]),
        ("u", vec![Step::Command("undo".into())]),
        ("x", vec![Step::Once(3)]),
    ] {
        assert_eq!(find(keys).steps, steps, "{keys}");
    }
    assert_eq!(
        (find("c").words.as_str(), find("c").line),
        ("change in wait, mode write", line("\"c\" ="))
    );
}

#[test]
fn a_mistake_is_told_with_its_line() {
    for (old, new, message) in [
        ("go word", "go wort", "\"wort\" is not a movement"),
        ("around-tag", "around-tug", "\"around-tug\" is not a part of the text"),
        ("delete line-end", "delete it", "\"delete it\" is not a step"),
        ("\"undo\"", "\"undo it\"", "\"undo it\" is not a step"),
        ("mode select", "mode b", "there is no mode \"b\""),
        ("in wait", "in b", "there is no mode \"b\""),
        ("true\nview = \"base\"", "true\nview = \"b\"", "there is no mode \"b\""),
        ("view = \"base\"", "view = \"b\"", "there is no mode \"b\""),
        ("[\"leave\"]", "[\"b\"]", "there is no set \"b\""),
        ("[\"leave\"]", "[]", "no mode has the set \"leave\""),
        ("counts = true", "count = true", "unknown field `count`"),
        ("prompt = \"write\"\n", "", "missing field `prompt`"),
        ("\"undo\"", "1", "a key needs one step or a list of steps"),
        ("\"u\" =", "\"d\" =", "duplicate key"),
    ] {
        let line = match old {
            "[\"leave\"]" if new == "[]" => line("[set.leave]"),
            "prompt = \"write\"\n" => 1,
            _ => line(old) + old.matches('\n').count(),
        };
        let (told, expected) = (refusal(old, new), format!("line {line} of its keys: {message}"));
        assert!(told.starts_with(&expected), "{told}");
    }
}

/// The user could not use the other keys again.
#[test]
fn a_mode_without_a_way_out_is_refused() {
    let message = |mode| {
        let line = line(&format!("[mode.{mode}]"));
        format!("line {line} of its keys: no key leaves the mode {mode:?}")
    };
    assert_eq!(refusal("\"mode base\"]", "\"mode write\"]"), message("write"));
    assert_eq!(refusal("\"ESC\" = \"mode base\"", "\"ESC\" = \"mode select\""), message("select"));
    // The way can go through another mode.
    let table = TABLE.replacen("\"ESC\" = \"mode base\"", "\"ESC\" = \"mode write\"", 1);
    assert!(KeysFile::read(&table).is_ok());
    // A mode that only a prompt has ends with the prompt.
    let table = format!("{TABLE}\n[mode.line]\ntag = \"[L]\"\n");
    assert!(KeysFile::read(&table).is_ok());
}
