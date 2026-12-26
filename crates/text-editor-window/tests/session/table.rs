//! A key table with modes.

use text_editor_plugin::Package;
use text_editor_window::KeyTable;

/// It edits with an operator and a target.
pub const TABLE: &str = r##"[start]
file = "base"
prompt = "prompt-write"
view = "view"
input = "write"
selection = "grow"
target = "wait"

[mode.base]
tag = "[B]"
cursor = "block"
counts = true
prompt = "prompt"
view = "view"
keys = ["goals", "scrolls", "base"]

[mode.write]
tag = "[W]"
types = true
prompt = "prompt-write"
keys = ["write"]

[mode.over]
tag = "[R]"
cursor = "underline"
replaces = true
keys = ["write"]

[mode.wait]
tag = "[O]"
counts = true
keys = ["goals", "objects"]

[mode.grow]
tag = "[G]"
moves = "characters"
counts = true
keys = ["grow", "goals", "scrolls"]

[mode.view]
tag = "[V]"
counts = true
keys = ["view"]
after = ["goals", "scrolls"]

[mode.prompt]
tag = "[P]"
counts = true
keys = ["choices", "goals", "base"]

[mode.prompt-write]
tag = "[W]"
types = true
keys = ["prompt-write"]

[names]
w = "save"
x = "save-and-quit"
q = "quit"
e = "open-file"

[set.goals]
"h" = "go left"
"l" = "go right"
"j" = "go down"
"k" = "go up"
"+" = "go row-down"
"-" = "go row-up"
"w" = "go word"
"e" = "go word-end"
"g g" = "go text-start"
"g e" = "go text-end"
"f CHAR" = "go find"
"' CHAR" = "go mark"
"; CHAR" = "go mark-line"
"/" = "go search"
"?" = "go search-backward"
"n" = "go match"
"N" = "go match-opposite"
"*" = "go word-match"
"#" = "go word-match-backward"
"H" = "go screen-top"
"M" = "go screen-middle"
"L" = "go screen-bottom"

[set.scrolls]
"C-d" = "go half-page-down"
"C-u" = "go half-page-up"
"C-v" = "go page-down"
"M-v" = "go page-up"
"J" = "go scroll-down"
"K" = "go scroll-up"
"T" = "line-to-top"
"Z" = "line-to-middle"
"B" = "line-to-bottom"

[set.choices]
"j" = "down"
"k" = "up"

[set.objects]
"i w" = "select inside-word"

[set.base]
"i" = "mode write"
"a" = ["mode write", "go right"]
"o" = ["open-below", "mode write"]
"R" = "mode over"
"v" = "mode grow"
"d" = "delete"
"c" = ["change", "mode write"]
"y" = "copy"
"x" = "delete right"
"p" = "put-after"
"\" CHAR" = "register"
"." = "repeat"
"u" = "undo"
"U" = "redo"
"m CHAR" = "mark"
"V" = "select-again"
"I" = ["mode write", "go typed-end"]
"q CHAR" = "record"
"Q CHAR" = "play"
"Q Q" = "play-again"
"C-b" = "go-back"
"C-f" = "go-forward"
"\\" = "literal"
":" = "run-command"

[set.write]
"ESC" = "mode base"
"C-o" = "once base"

[set.prompt-write]
"ESC" = "mode prompt"

[set.grow]
"ESC" = "mode base"
"d" = ["delete", "mode base"]
"p" = ["put-after", "mode base"]
">" = ["indent", "mode base"]

[set.view]
"y" = "copy"
"v" = "mode grow"
"g r" = "press g"
"\\" = "literal"
"##;

/// Reads a table from a package.
pub fn read(table: &str) -> Result<KeyTable, String> {
    let manifest = "id = 'keys'\nname = 'Keys'\nversion = '1.0.0'\ninterface = '1'\n\
        keys = 'keys.toml'\n";
    let files = [("plugin.toml", manifest), ("keys.toml", table)];
    let files = files.map(|(name, text)| (name.to_owned(), text.into())).into();
    let (_, bytes) = text_editor_plugin::pack(&files)?;
    Ok(KeyTable::read(&Package::read(&bytes)?)?.remove(0))
}
