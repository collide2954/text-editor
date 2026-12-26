//! A comparison of generated keys with the real program. It needs `vim` and runs only on request:
//! `cargo test -p text-editor-vim --test vim_compare -- --ignored`
//!
//! `CASES`, `SHORTEST` and `LONGEST` set the number of the cases and of their commands, and `SEED`
//! selects others. `DIFFERENCES` is a file for the cases with another result, and `SAMPLE` one for
//! those with the same result, which `sample.json` has.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]
#![allow(dead_code, reason = "each test program uses a part of the session")]

mod session;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::Command;

use serde_json::json;
use session::{Session, TEXTS, table};

struct Case {
    /// The place in the list of texts.
    text: usize,
    line: usize,
    column: usize,
    /// The keys of each command.
    commands: Vec<String>,
}

/// The parts of generated sequences. A `#` stands for a character of the text, and `§` for `#`.
const MOTIONS: &[&str] = &[
    "h", "j", "k", "l", "w", "W", "b", "B", "e", "E", "ge", "gE", "0", "^", "$", "g_", "f#", "F#",
    "t#", "T#", ";", ",", "gg", "G", "%", "{", "}", "|", "_", "+", "-", "[(", "])", "[{", "]}",
    "`a", "'a", "``", "''", "`[", "'[", "`]", "']", "`<<", "'<<", "`>", "'>", "n", "N", "*", "§",
    "/on<RET>", "/e<RET>", "?t<RET>", "/a <RET>",
];
const OBJECTS: &[&str] = &[
    "iw", "aw", "iW", "aW", "ip", "ap", "i\"", "a\"", "i'", "a'", "i`", "a`", "i(", "a(", "i[",
    "a[", "i{", "a{", "i<<", "a<<", "it", "at",
];
const OPERATORS: &[&str] = &["d", "c", "y", "gu", "gU", "g~", ">", "<<"];
/// The registers for commands that fill one, and for those that insert one.
const REGISTERS: &[&str] = &["\"a", "\"b", "\"A", "\"_"];
const FILLED: &[&str] = &["\"a", "\"b", "\"A", "\"1", "\"-"];
const CHANGES: &[&str] = &[
    "x",
    "X",
    "D",
    "C",
    "s",
    "S",
    "p",
    "P",
    "gp",
    "gP",
    "J",
    "gJ",
    "~",
    "r#",
    "i",
    "I",
    "a",
    "A",
    "o",
    "O",
    "R",
    ".",
    ".",
    "u",
    "<C-r>",
    "yy",
    "dd",
    "cc",
    "Y",
    "guu",
    "gUU",
    ">>",
    "<<<<",
    "ma",
    "ma",
    "ib<ESC>Wgi",
    "gv",
    "gvd",
    "gv<ESC>",
    "<C-o>",
    "<TAB>",
    "qxxjq",
    "qyfeihi<ESC>q",
    "qzddq",
    "qzwdwq",
    "@x",
    "@y",
    "@z",
    "@x@@",
];
const VISUAL: &[&str] = &[
    "d", "c", "y", "u", "U", "~", "J", "gJ", "r#", "p", "P", "<ESC>", "o", "I", "A", "C", "S", "R",
    "D", "X", "Y", "O", ">", "<<",
];

/// A generator of numbers with a fixed start, so that each run compares the same sequences.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % end as u64).unwrap()
    }

    fn of<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len())]
    }

    fn count(&mut self) -> String {
        if self.below(4) == 0 { (self.below(3) + 2).to_string() } else { String::new() }
    }

    fn command(&mut self) -> String {
        let count = self.count();
        let has_register = self.below(8) == 0;
        match self.below(9) {
            0..3 => count + self.of(MOTIONS),
            3..5 => {
                let operator = self.of(OPERATORS);
                let target = if self.below(3) == 0 {
                    self.of(OBJECTS).to_owned()
                } else {
                    let count = self.count();
                    // At the start of a line, Vim changes the case of a character by accident.
                    match self.of(MOTIONS) {
                        "h" | "0" | "^" | "|" if operator.starts_with('g') => "w".to_owned(),
                        motion => count + motion,
                    }
                };
                let register = if has_register { self.of(REGISTERS) } else { "" };
                self.typed(register.to_owned() + &count + operator + &target, operator == "c")
            }
            5..7 => {
                let change = self.of(CHANGES);
                // Without enough positions, Vim stays, and the editor goes to the first one.
                let count =
                    if ["<C-o>", "<TAB>"].contains(&change) { String::new() } else { count };
                let types =
                    "CsSiIaAoOR".contains(change) || change == "cc" || change.ends_with("gi");
                let register = match change {
                    "p" | "P" | "gp" | "gP" if has_register => self.of(FILLED),
                    "x" | "X" | "D" | "C" | "s" | "S" | "yy" | "dd" | "cc" | "Y"
                        if has_register =>
                    {
                        self.of(REGISTERS)
                    }
                    _ => "",
                };
                self.typed(register.to_owned() + &count + change, types)
            }
            _ => {
                let mode = self.of(&["v", "V", "<C-v>"]);
                let mut keys = mode.to_owned();
                for _ in 0..=self.below(2) {
                    keys += &self.count();
                    keys += if self.below(4) == 0 { self.of(OBJECTS) } else { self.of(MOTIONS) };
                }
                // These keys have an own meaning in the other modes, as in Evil.
                let change = match self.of(VISUAL) {
                    "I" | "A" if mode != "<C-v>" => "d",
                    ">" | "<<" if mode == "<C-v>" => "d",
                    change => change,
                };
                let types = "cIACSR".contains(change);
                // Text with a new line in a block has its own rules.
                keys + &self.typed(change.to_owned(), types).replace("<RET>", "") + "<ESC>"
            }
        }
    }

    fn typed(&mut self, keys: String, types: bool) -> String {
        if !types {
            return keys;
        }
        let text = self.of(&["", "x", "new ", "a<RET>b", "ab<DEL>c", "xyz"]);
        keys + text + "<ESC>"
    }
}

/// Converts the keys to the characters that a terminal sends.
fn raw(keys: &str) -> String {
    let mut raw = String::new();
    let mut rest = keys;
    while let Some(character) = rest.chars().next() {
        let own = rest.strip_prefix('<').filter(|own| !own.starts_with('<'));
        if let Some(name) = own.and_then(|own| own.split('>').next()) {
            raw.push(match name {
                "ESC" => '\x1b',
                "RET" => '\r',
                "TAB" => '\t',
                "DEL" => '\x08',
                _ => char::from(name.strip_prefix("C-").unwrap().as_bytes()[0] & 0x1f),
            });
            rest = &rest[name.len() + 2..];
        } else {
            raw.push(character);
            let is_pair = rest.starts_with("<<");
            rest = &rest[character.len_utf8() + usize::from(is_pair)..];
        }
    }
    raw
}

const SCRIPT: &str = r#"
set nocompatible encoding=utf-8 backspace=indent,eol,start autoindent copyindent nosmartindent expandtab
set shiftwidth=4 tabstop=8 nojoinspaces virtualedit= whichwrap= noswapfile smartcase cpoptions=aABceFs
set timeoutlen=0 ttimeoutlen=0 undolevels=1000 matchpairs=(:),{:},[:] startofline
let results = []
for case in json_decode(join(readfile($CASES), "\n"))
  enew!
  for name in split('ab0123456789-', '\zs')
    call setreg(name, [])
  endfor
  call setreg('"', 'Reg')
  silent! call setcharsearch({'char': ''})
  set undolevels=-1
  call setline(1, case.lines)
  set undolevels=1000
  silent! call feedkeys("iQ\<Esc>u", 'xt')
  call setreg('"', 'Reg')
  for name in split('xyz', '\zs')
    call setreg(name, [])
  endfor
  let @/ = ''
  let v:searchforward = 1
  clearjumps
  execute 'normal! ' .. case.line .. 'G' .. case.column .. '|'
  for keys in case.commands
    let own = getreginfo('"')
    " The editor searches for a word with its case.
    let &ignorecase = keys !~# '[*#]' && (@/ !~# '^\\<' || keys =~# '[/?]')
    silent! call feedkeys(keys, 'xt')
    " The clipboard of the editor does not change with another register.
    if keys[0] ==# '"' && !empty(own)
      call setreg('"', {'points_to': own.points_to})
    endif
  endfor
  let where = getcurpos()
  call add(results, [getline(1, '$'), where[1], charcol('.'), getreg('"'), getregtype('"')])
endfor
call writefile([json_encode(results)], $RESULTS)
qall!
"#;

/// The lines, the place of the cursor, and the unnamed register with its type.
type Result = (Vec<String>, usize, usize, String, String);

fn ask_vim(cases: &[Case]) -> Vec<Result> {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name);
    let list: Vec<_> = cases
        .iter()
        .map(|case| {
            let lines: Vec<_> = TEXTS[case.text].lines().collect();
            let commands: Vec<_> = case.commands.iter().map(|keys| raw(keys)).collect();
            json!({ "lines": lines, "line": case.line, "column": case.column, "commands": commands })
        })
        .collect();
    std::fs::write(path("cases"), serde_json::to_vec(&list).unwrap()).unwrap();
    std::fs::write(path("script"), SCRIPT).unwrap();
    let status = Command::new("vim")
        .args(["-u", "NONE", "-i", "NONE", "-n", "-N", "-es", "-S"])
        .arg(path("script"))
        .env("CASES", path("cases"))
        .env("RESULTS", path("results"))
        .status();
    status.unwrap();
    serde_json::from_slice(&std::fs::read(path("results")).unwrap()).unwrap()
}

fn cases() -> Vec<Case> {
    let start: u64 = std::env::var("SEED").map_or(0, |start| start.parse().unwrap());
    let mut random = Random(0x2545_F491_4F6C_DD1D ^ start);
    let number = std::env::var("CASES").map_or(2_000, |number| number.parse().unwrap());
    let limit = |name: &str, other| std::env::var(name).map_or(other, |own| own.parse().unwrap());
    let (shortest, longest) = (limit("SHORTEST", 1), limit("LONGEST", 5));
    let mut cases = Vec::new();
    for _ in 0..number {
        let place = random.below(TEXTS.len());
        let text = TEXTS[place];
        let lines: Vec<_> = text.lines().collect();
        let line = random.below(lines.len());
        let column = random.below(lines[line].len().max(1));
        let mut commands = Vec::new();
        for _ in 0..shortest + random.below(longest - shortest + 1) {
            commands.push(random.command());
        }
        let characters: Vec<char> = text.chars().filter(|own| *own != '\n').collect();
        for keys in &mut commands {
            while keys.contains('#') {
                let character = characters[random.below(characters.len())];
                let name = if character == '<' { "<<".into() } else { character.to_string() };
                *keys = keys.replacen('#', &name, 1);
            }
            *keys = keys.replace('§', "#");
        }
        cases.push(Case { text: place, line: line + 1, column: column + 1, commands });
    }
    cases
}

/// Returns the text of a register without the spaces that fill the lines of a block.
fn trimmed(text: &str) -> String {
    text.split('\n').map(str::trim_end).collect::<Vec<_>>().join("\n")
}

#[test]
#[ignore = "it needs vim"]
fn generated_sequences_have_the_same_result_as_in_vim() {
    let table = table();
    let cases = cases();
    let expected = ask_vim(&cases);
    assert_eq!(cases.len(), expected.len());
    let mut wrong = String::new();
    let mut sample = Vec::new();
    let mut number = 0;
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for (case, (lines, line, column, register, _)) in cases.iter().zip(&expected) {
        let mut session = Session::new(TEXTS[case.text], &table);
        session.prepare(case.line, case.column);
        for keys in &case.commands {
            session.press(keys);
            session.press("<ESC>");
        }
        let mut text = session.text();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let (wanted, place) = (lines.join("\n") + "\n", (*line, *column));
        let kind = match (text == wanted, session.place() == place) {
            (true, true) if trimmed(&session.clipboard) == trimmed(register) => {
                let start = json!([case.text, case.line, case.column, case.commands]);
                let end = json!([text, place.0, place.1, session.clipboard]);
                sample.push(format!("[{start}, {end}]"));
                continue;
            }
            (true, true) => "register",
            (true, false) => "cursor",
            _ => "text",
        };
        number += 1;
        *kinds.entry(kind).or_default() += 1;
        let _ = writeln!(
            wrong,
            "{kind} {:?} at {}:{} of {:?}\n  vim    {wanted:?} {place:?} {:?}\n  editor {text:?} {:?} {:?}",
            case.commands.join(" "),
            case.line,
            case.column,
            TEXTS[case.text],
            register,
            session.place(),
            session.clipboard,
        );
    }
    if let Ok(path) = std::env::var("DIFFERENCES") {
        std::fs::write(path, &wrong).unwrap();
    }
    if let Ok(path) = std::env::var("SAMPLE") {
        std::fs::write(path, format!("[\n{}\n]\n", sample.join(",\n"))).unwrap();
    }
    assert!(number == 0, "{number} of {} differ: {kinds:?}", cases.len());
}

#[test]
#[ignore = "it shows the result of the keys in DEBUG_KEYS"]
fn shows_one() {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    for commands in var("DEBUG_KEYS").lines() {
        let mut session = Session::new(&var("DEBUG_TEXT"), &table());
        session.prepare(var("DEBUG_LINE").parse().unwrap(), var("DEBUG_COLUMN").parse().unwrap());
        for keys in commands.split('§') {
            session.press(keys);
            println!(
                "> {keys:?} {:?} {:?} {:?}",
                session.text(),
                session.place(),
                session.clipboard
            );
        }
    }
}
