# text-editor

An editor in Rust that keeps the keys, the minibuffer and the self-explaining help of Emacs. It has no
extension language. Languages are plugins in WebAssembly. Each one stands alone, with its own version
and its own download.

It is at an early stage. It opens files on this computer. It has several cursors, an undo tree, colors
for Rust and Python, staging and commits, and a terminal. A language server gives the errors, the names
that can go on, definitions, documentation, new names and the usual form of a file. Search, panes,
settings and SSH are still missing.

| Crate | Work |
|:--|:--|
| `text-editor` | The window, drawn with iced |
| `text-editor-window` | The keys, the commands and the open file, without the drawing |
| `text-editor-text` | The text, its cursors and an undo tree |
| `text-editor-protocol` | The messages between the window and the host |
| `text-editor-plugin` | What a plugin says about itself, and the package that brings it |
| `text-editor-host` | The program beside the files, which runs Git, language servers and shells |

## Build

`rustup` installs the right version of Rust and `rust-analyzer` from `rust-toolchain.toml`. The host
also needs a C compiler and `cmake`.

```sh
cargo test --workspace
cargo build --release
```

On Linux, these commands put the editor, its launcher and its icon into the home folder:

```sh
install -D --target-directory ~/.local/bin target/release/text-editor target/release/text-editor-host
cp --recursive crates/text-editor/linux/share ~/.local
update-desktop-database ~/.local/share/applications
```

The last one lets the file manager offer the editor for text files. The Linux package of a release has
the same folders. The first two options of `tar` leave the folders that are already there as they are:

```sh
tar --extract --no-overwrite-dir --keep-directory-symlink \
    --file text-editor-linux.tar.gz --strip-components 1 --directory ~/.local
update-desktop-database ~/.local/share/applications
```

After `cargo install cargo-watch --locked`, these commands build the editor again after each change of
the source:

```sh
cargo dev
cargo dev-release
```

The first one makes the debug build in `target/debug`, which is ready much sooner. They start nothing.
On Windows, close the editor of that folder first, because a program that runs cannot be replaced.

A save puts the file into the usual form of its language first. `--no-format` turns that off.

The window is light or dark like the desktop. Scrolls, panes and lists move for about a tenth of a
second, and not at all when GNOME is set to reduced motion or Windows shows no animations.

## Keys

The keys are those of Emacs, and `M-x` lists every command. These are new:

| Key | Work |
|:--|:--|
| `TAB`, `C-n`, `C-p` | In the list of names, take one or move. `TAB` then goes to the next argument |
| `C-x b` | Go to another open file, `*terminal*`, `*help*` or `*Completions*` |
| `C-x k` | Close the file or the pane with the cursor. It asks before a change is lost or a program ends |
| `C-x s` | Save every changed file |
| `C-RET` | Run the selection, or else the cell or the line, with Python in the terminal |
| `C-x t`, `C-x o` | Open a terminal, or go between it and the file |
| `C-x v a`, `C-x v c` | Stage the file, or commit |
| `M-.`, `M-,` | Go to the definition of a name, or back |
| `C-h .` | Show the documentation of a name in `*help*`, until `q` |
| `C-c r` | Rename in every file |
| `C-c y`, `C-c n` | Say yes or no to a question in the bottom line, which never takes the keyboard. In a terminal, use `M-x answer-yes` and `M-x answer-no` |
| `M-g n` | Go to the next error |
| `C-S-up`, `C-S-down` | Add a cursor |

## Window

The line below each pane is the one of Emacs:

```text
U:**-  count.rs  Bot  (18,50)  Git:main  (Rust)  1 error
```

`**` is a changed text, `--` one without changes, and `%%` a file that cannot be written. `U(DOS)` has
the line ends of Windows. Then come the name, the part of the text in the pane, the line and the
column, which both count from one, the branch, the language and the errors.

Beside the text, `!` marks a line with an error or a warning, and `‹` and `›` a line that goes on. The
bars on the right compare the text with the one that is staged, also before a save: green for new
lines, blue for changed lines and a red mark where lines are gone. A file that Git does not know has no
bars.

The last line of the window takes the text for a command and shows the best match behind it:

```text
M-x git-commit   C-x v c   Commits what is staged.          1 of 2, TAB shows all
```

`RET` takes it. `C-n`, `C-p` and the arrows go to the next match and back. `TAB` writes the letters that
are clear, and when there are none it opens `*Completions*` with every choice, its keys and what it
does. `M-x` puts the commands that you used last first, also after a restart. Their names are in
`~/.local/share/text-editor/commands`.

## Plugins

The editor comes without plugins. When you open a file and there is a plugin for it that is not
installed, the bottom line offers it. The editor contacts GitHub only after a yes, or when you run one
of the first two commands with `M-x`:

| Command | Work |
|:--|:--|
| `install-plugin` | Downloads a plugin by its name |
| `update-plugins` | Looks for new versions and asks about each one |
| `restore-plugin` | Goes back to the version before |

The editor compares each download with its SHA-256. Plugins stay on the computer of the window, in
`~/.local/share/text-editor/plugins`, with their old versions. The window sends them to the host, which
downloads nothing. The host asks before it runs the programs of a plugin, and again when a new
version wants another program or another argument. A program has a name and no path, so it never comes
from the opened project. A no holds until the editor ends.

`--plugin` uses a package for one session in place of the installed plugin:

```sh
cargo xtask plugin pack rust out
text-editor --plugin out/rust-1.0.0.tar.gz src/main.rs
```

A plugin is a folder in `plugins` with a `plugin.toml` and the licenses of its files. The manifest has
its `id` and `version`, and as `interface` the versions of the plugin interface that it works with. This
editor has the interface 1.1.0, and takes the newest release of a plugin that fits. A list in
`text-editor-window` names each plugin, so that the editor can offer it without the internet.

A `[server]` in the manifest names a language server. With `[[server]]` a plugin has several for each
file. Then `tasks` says what each one does: `errors`, `names` or `format`. A question goes to the first
server with its task, and the errors come from all of them. When two servers mark the same part of the
text, the window shows only one of them. `options` are settings that a server gets at its start, each
`true` or `false`.

With `interpreter = "python"` in the manifest, the servers look into the Python environment of the
project: one of Pixi, or else `.venv`, in the folder of the project or in one above it in the same
repository. Without one, they take the Python of the path. `M-x choose-environment` offers all that the
project has, and takes any other folder too. The choice counts first, also after a restart, and new
terminals start with its programs. The host keeps it in `environments.json` beside the plugins.

`C-RET` runs code of such a file: the selection, or else the cell between two lines with `# %%`, or else
the line. When the shell waits in the terminal, the Python of the project starts first. Code for a busy
Python waits. A line goes to Python as it is, and longer code through a file, so that errors have the
right lines.

The Rust plugin has a tree-sitter grammar in WebAssembly and names its language server. The Python plugin
has a grammar, its own rules for the colors in `highlights.scm`, and two servers: `ty` for types and
names, and `ruff` for its rules and the usual form. Files from other projects have a
lock with their version, address and SHA-256. The tests compare the files with it, and
`cargo xtask grammars fetch` downloads them again.

A tag such as `rust-v1.0.0` tests, packs and releases one plugin. Each change of the editor is tested
with the newest release of each plugin that fits. `tests/released.rs` of the host needs a short text for
each file extension of a plugin.

## Use

This editor is made for one person. It takes no issues or pull requests. Fork it if you want to use or
change it.

## License

Apache License 2.0