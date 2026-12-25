# text-editor

An editor in Rust that keeps the keys, the minibuffer and the self-explaining help of Emacs. It has no
extension language. Languages are plugins in WebAssembly. Each one stands alone, with its own version
and its own download.

It is at an early stage. It opens files on this computer, and it lists folders like `dired`. It has
several cursors, an undo tree, colors for Go and Rust, staging and commits, and a terminal. A language
server gives the errors, the names that can go on, definitions, documentation, new names and the usual
form of a file. Search, panes, settings and SSH are still missing.

| Crate | Work |
|:--|:--|
| `text-editor` | The window, drawn with iced |
| `text-editor-window` | The keys, the commands and the open file, without the drawing |
| `text-editor-text` | The text, its cursors and an undo tree |
| `text-editor-protocol` | The messages between the window and the host |
| `text-editor-plugin` | What a plugin says about itself, and the package that brings it |
| `text-editor-host` | The program beside the files, which copies and moves them and runs Git, language servers and shells |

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

A save puts the file into the usual form of its language first. In a Go file it also adds the imports
that are missing and removes those that nothing uses. `--no-format` turns both off.

The window is light or dark like the desktop. Scrolls, panes and lists move for about a tenth of a
second, and not at all when GNOME is set to reduced motion or Windows shows no animations.

## Keys

The keys are those of Emacs, and `M-x` lists every command. These are new:

| Key | Work |
|:--|:--|
| `TAB`, `C-n`, `C-p` | In the list of names, take one or move. `TAB` then goes to the next argument |
| `C-x d`, `C-x C-j` | List a folder, or the one of the file |
| `C-x b` | Go to another open file, `*terminal*`, `*help*` or `*Completions*` |
| `C-x k` | Close the file or the pane with the cursor. It asks before a change is lost or a program ends |
| `C-x s` | Save every changed file |
| `C-x t`, `C-x o` | Open a terminal, or go between it and the file |
| `C-c t`, `C-c T` | Run the test at the cursor, or all tests in the folder of the file, in the terminal |
| `C-x v a`, `C-x v c` | Stage the file, or commit |
| `M-.`, `M-,` | Go to the definition of a name, or back |
| `C-h .` | Show the documentation of a name in `*help*`, until `q` |
| `C-c r` | Rename in every file |
| `C-c y`, `C-c n` | Say yes or no to a question in the bottom line, which never takes the keyboard. In a terminal, use `M-x answer-yes` and `M-x answer-no` |
| `M-g n` | Go to the next error |
| `M-g l` | Go to the last line of a file that the terminal names, and then to the one above. A click on it works too |
| `M-;` | Change the line or the selected lines to comments, or back |
| `C-S-up`, `C-S-down` | Add a cursor |

## Folders

Without a path, the editor starts with the listing of the folder where it starts. A listing takes the
present pane and has the keys of `dired`:

| Key | Work |
|:--|:--|
| `RET`, `^`, `q` | Open the file or the folder, go to the folder above, or go back to the last file |
| `i`, `TAB` | Open the folder in place, or close it |
| `C-o` | Show the file at the cursor in the pane below, or stop that. The pane follows the cursor |
| `g`, `s` | Read the folder again, or sort by name, by date or by size |
| `(`, `C-x M-o` | Show the full line of `ls -l`, or hide what Git ignores |
| `m`, `u`, `DEL` | Mark the file, remove its mark, or remove the one above |
| `U`, `t`, `* /` | Remove all marks, turn them around, or mark all folders |
| `C`, `R`, `D` | Copy, move or rename, or delete the marked files, or else the one at the cursor |
| `d`, `x` | Mark the file with `D`, or delete the files with that mark |
| `+` | Make a folder |
| `C-x C-q` | Change the names as text. `C-c C-c` shows the changes and a second one makes them. `C-c C-k` stops |
| `C-/` | Take back the marks and the new names, and then the last work in this listing |

Before a file changes, its line shows where it goes, and the last line of the window asks. No work
replaces a file that is already there. Copies run beside your other work.

Deleted files go to the recycle bin of the system, and one `C-/` brings all of them back. Where there is
no recycle bin, the editor deletes nothing and says so. A move to another disk copies the file and puts
the original into the recycle bin.

The letters after a name are those of `git status`, and what Git ignores is gray. The pane of `C-o` does
not open the file, so it cannot change it and starts no language server.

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
downloads nothing. The host asks before it runs a program for a plugin, and again when a new version
wants another program. That program has a name and no path, so it never comes from the opened project. A
no holds until the editor ends.

`--plugin` uses a package for one session in place of the installed plugin:

```sh
cargo xtask plugin pack rust out
text-editor --plugin out/rust-1.0.0.tar.gz src/main.rs
```

A plugin is a folder in `plugins` with a `plugin.toml` and the licenses of its files. The manifest has
its `id` and `version`, and as `interface` the versions of the plugin interface that it works with. This
editor has the interface 1.1.0, and takes the newest release of a plugin that fits. A list in
`text-editor-window` names each plugin, so that the editor can offer it without the internet.

The plugins for Go and Rust have a tree-sitter grammar in WebAssembly and name their language server,
`gopls` or `rust-analyzer`, which you install yourself. As `comment` they name the sign that starts a
comment. Files from other projects have a lock with their version, address and SHA-256. The tests
compare the files with it, and `cargo xtask grammars fetch` downloads them again.

A plugin with a grammar can also bring the commands for tests. The Go plugin has these:

```toml
[tests]
program = "go"
query = "tests.scm"
one = ["test", "-v", "-run", "^{name}$"]
all = ["test"]
```

The query finds each `@test` with its `@name` in the tree of the grammar. The words of `one` run the test
around the cursor, with `{name}` for its name and `{file}` for the name of its file. The words of `all`
run all tests in the folder of the file.

A tag such as `rust-v1.0.0` tests, packs and releases one plugin. Each change of the editor is tested
with the newest release of each plugin that fits. `tests/released.rs` of the host needs a short text for
each file extension of a plugin.

## Use

This editor is made for one person. It takes no issues or pull requests. Fork it if you want to use or
change it.

## License

Apache License 2.0