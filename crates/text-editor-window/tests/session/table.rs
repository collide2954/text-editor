//! A key table with modes.

use text_editor_plugin::Package;
use text_editor_window::KeyTable;

/// It edits with an operator and a target.
pub const TABLE: &str = r#"[start]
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
keys = ["goals", "base"]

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
keys = ["grow", "goals"]

[mode.view]
tag = "[V]"
counts = true
keys = ["view"]
after = ["goals"]

[mode.prompt]
tag = "[P]"
counts = true
keys = ["choices", "goals", "base"]

[mode.prompt-write]
tag = "[W]"
types = true
keys = ["prompt-write"]

[set.goals]
"h" = "go left"
"l" = "go right"
"j" = "go down"
"k" = "go up"
"w" = "go word"
"e" = "go word-end"
"g g" = "go text-start"
"g e" = "go text-end"
"f CHAR" = "go find"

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
"\\" = "literal"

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
"#;

/// Reads a table from a package.
pub fn read(table: &str) -> Result<KeyTable, String> {
    let manifest = "id = 'keys'\nname = 'Keys'\nversion = '1.0.0'\ninterface = '1'\n\
        keys = 'keys.toml'\n";
    let files = [("plugin.toml", manifest), ("keys.toml", table)];
    let files = files.map(|(name, text)| (name.to_owned(), text.into())).into();
    let (_, bytes) = text_editor_plugin::pack(&files)?;
    Ok(KeyTable::read(&Package::read(&bytes)?)?.remove(0))
}
