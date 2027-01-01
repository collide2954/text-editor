# text-editor

A text editor in Rust with the keys, the minibuffer and the built-in help of Emacs. It does not have an
extension language. Each programming language, theme, mode line and chat client is a separate plugin with its
own version and download. The torrent client, the Studio for Python cells, the list of the next keys and the
keys of Vim are plugins too. All code of plugins is WebAssembly.

Development is at an early stage. The editor opens local files, lists folders like `dired`, and has multiple
cursors, an undo tree, syntax highlighting for Go, Python and Rust, and a terminal. A view like the one of
Magit stages and commits the changes in Git. Language servers provide diagnostics with their fixes,
completion, signatures, definitions, references, symbols, documentation, rename and formatting. Settings and
SSH are still missing.

| Crate | Contents |
|:--|:--|
| `text-editor` | The window, drawn with iced |
| `text-editor-window` | The state of the window, without the drawing: key bindings, commands and open files |
| `text-editor-text` | The text buffer, the selections and the undo tree |
| `text-editor-protocol` | The messages between the window and the host |
| `text-editor-plugin` | The plugin manifest and the package format |
| `text-editor-host` | The host process, which reads, writes, copies and moves files, and runs Git, language servers and shells |
| `text-editor-interface` | The messages between the editor and the code of a plugin |

Each plugin has a folder named after its ID, in the folder of its type in `plugins`:

| Folder | Plugins |
|:--|:--|
| `languages` | Colors, indentation, language servers and tests for a programming language |
| `themes` | The look of the window and of its mode lines |
| `keys` | Key bindings, and hints for the keys |
| `clients` | Clients for network services, such as Telegram |
| `tools` | Commands for the files and packages of a project, such as Pixi |

A plugin with code has its crate in `code`, such as `plugins/clients/telegram/code`, with the name
`wasm-plugin-telegram`. The editor and the host do not depend on these crates.

## Build

`rustup` installs the Rust version in `rust-toolchain.toml`, with `rust-analyzer`. The host also needs a
C compiler and `cmake`.

```sh
cargo test --workspace
cargo build --release
```

The tests with a real `pixi` download small packages. They use the `pixi` in `PATH`, or the one in the
variable `TEXT_EDITOR_PIXI`:

```sh
cargo test --package wasm-plugin-pixi --test pixi -- --ignored
```

The tests with a real kernel use the Python in `TEXT_EDITOR_PYTHON`, the folder of an environment. Pixi
creates one with all packages that they need:

```sh
export TEXT_EDITOR_PYTHON="$PWD/plugins/tools/studio/code/tests/python/.pixi/envs/default"
pixi run --locked --manifest-path plugins/tools/studio/code/tests/python \
    cargo test --package wasm-plugin-studio --lib --test python -- --ignored
```

On Linux, these commands install the editor, its launcher and its icon in the home folder:

```sh
install -D --target-directory ~/.local/bin target/release/text-editor target/release/text-editor-host
cp --recursive crates/text-editor/linux/share ~/.local
update-desktop-database ~/.local/share/applications
```

The last command registers the editor for text files, so that the file manager lists it. Releases have a
Linux package with the same folders. It requires glibc 2.35, which Ubuntu 22.04, Debian 12 and Fedora 36
already have. The first two options of `tar` keep existing folders and links unchanged:

```sh
tar --extract --no-overwrite-dir --keep-directory-symlink \
    --file text-editor-linux.tar.gz --strip-components 1 --directory ~/.local
update-desktop-database ~/.local/share/applications
```

After `cargo install cargo-watch --locked`, these commands rebuild the editor after each change to the
source:

```sh
cargo dev
cargo dev-release
```

`cargo dev` makes a debug build in `target/debug`, which takes much less time. Neither command starts the
editor. On Windows, first close an editor that runs from the folder of the build, because Windows does not
replace a running program.

Saving a file formats it first. In a Go file it also adds missing imports and removes unused ones.
`--no-format` turns off both.

The window follows the light or dark setting of the desktop. Scrolling, panes and lists are animated for
about 0.1 s. After a jump, the line of the cursor lights up and fades within 0.5 s. The animations are off
if reduced motion is on in GNOME, or if animation effects are off in Windows.

`cargo xtask source out` writes the source of the last commit into a zip file in `out`. The file contains
neither the history nor the files for Git, such as `.gitignore` and `.github`.

The window uses iced, with patches for the faults that the editor would otherwise have to work around.
[`third-party/iced`](third-party/iced/README.md) lists them and has the steps to change one.

## Keys

The key bindings are those of Emacs, and `M-x` lists every command. A plugin can replace them, such as
[the one for Vim](#vim). Besides the keys for movement and editing, these are the main ones:

| Key | Action |
|:--|:--|
| `TAB`, `C-n`, `C-p` | In the completion list, accept the completion, or select the next or previous one. `TAB` then jumps to the next placeholder |
| `TAB`, `S-TAB` | Indent the line or the selected lines, or remove one indentation unit |
| `C-/`, `C-S-z` | Undo or redo one word, one line break or one command |
| `C-k` | Cut to the end of the line, or of the row of a wrapped line. Repeated cuts go to the clipboard together |
| `C-x d`, `C-x C-j` | List a folder, or the folder of the file |
| `C-x p f` | [Find a file of the project](#find-a-file) from some letters of its path |
| `C-x p g` | [Search the files of the project](#search-a-project), and edit the lines with matches |
| `C-x p r` | [Replace a text in the files of the project](#replace), with all changes on the screen first |
| `C-x b` | Switch to another open file, `*terminal*`, `*help*`, `*Completions*` or `*trust*` |
| `C-x k` | Close the file or the pane with the cursor. It asks first if there are unsaved changes or a running program |
| `C-x s` | Save every changed file |
| `C-x C-w` | Save under another name, and continue in the new file. In `*scratch*`, `C-x C-s` does the same |
| `C-s`, `C-r` | Search forward or backward |
| `M-%` | [Replace](#replace) a text in the file or the selection |
| `M-g g` | Go to a line such as `120`, or to a line and a column such as `120:8` |
| `C-'`, `M-g c` | Type two letters. Each place on the screen with them has a label, and the letters of the label jump there |
| `C-x C-c` | Quit. It asks first if there are unsaved changes or a running program |
| `C-RET` | Run the selection in the Python prompt of the terminal, or else the cell or the line at the cursor |
| `C-x t` | Open a terminal in the folder of the file or of the listing, or go to it |
| `C-x 2`, `C-x 3`, `C-x o` | Divide the [pane](#panes), or go to the next one |
| `C-x C-j` in the terminal | Show the terminal output as text, or return to the shell |
| `C-c t`, `C-c T` | Run the test at the cursor, or every test in the folder of the file, in the terminal |
| `C-x g` | List the changes of the Git repository in [`*git*`](#git), to stage and commit them |
| `C-x v a`, `C-x v c` | Stage the file, or commit with a message of one line |
| `M-.`, `M-,` | Go to the definition, or go back |
| `M-g i` | List the symbols of the file, such as functions and types, with the current one selected. Type to filter the list |
| `C-x p s` | Search the symbols of the project while you type. `TAB` lists all matches, and `RET` jumps to the selected one |
| `M-?` | List every use of the name at the cursor. Type to filter the list, and `RET` jumps to the selected one |
| `C-=`, `M-=` | Grow the selection to the next larger part of the syntax, such as an expression or a function, or shrink it back |
| `C-h .` | Show the documentation of the name at the cursor in `*help*`. `q` closes it |
| `C-c r` | Rename in every file. One `C-/` undoes it in all of them |
| `C-c a` | List the fixes and refactorings for the cursor or the selection, such as an import or the missing arms of a `match`. The pane shows the changes of the selected one, and `RET` applies it |
| `C-c f` | Apply the fix for the error at the cursor. If there are several, list them |
| `C-c m` | Move to the next [merge conflict](#conflicts) in the file, and take one version or both |
| `C-c y`, `C-c n` | Answer yes or no to a question in the minibuffer. A question never takes the keyboard focus. In a narrow window, the keys are on its last line. In a terminal, use `M-x answer-yes` and `M-x answer-no` |
| `M-g n` | Go to the next error or warning |
| `M-g l` | Open the last file and line in the terminal output, and then the one above it. A click works too |
| `M-;` | Comment or uncomment the line or the selected lines |
| `C-S-up`, `C-S-down` | Add a cursor. If several cursors have copied a text, as many cursors each paste their own part |

A prompt in the minibuffer has the same keys for movement and editing as a file, such as `C-a`, `C-k` and
`M-DEL`. The input for a path starts with the folder of the current file. A second absolute path after it,
or a path from `~`, replaces the folder. A key sequence such as `C-x o` closes the prompt like `C-g`, and then
runs its command.

A long line of code scrolls to the side, and a long line of prose is wrapped at its words, without a change
of the text. Prose is a file such as `.md`, `.txt` or `README`, or the message of a commit. As in the
`visual-line-mode` of Emacs, `C-n`, `C-p`, `C-a`, `C-e` and `C-k` then go by the rows on the screen, and the
mode line shows `Wrap`. `M-x wrap-lines` switches the wrapping of the present file.

The editor marks the bracket at the cursor and its partner. It shows a color value such as `#3584e4` or
`rgb(53, 132, 228)` on its own color, except in a comment. A short value such as `#fff` has to be a whole
string or a constant.

Indentation follows the brackets of the code. `RET` indents the new line, one unit deeper after an opening
bracket, and a closing bracket at the start of a line returns to the line of its opening bracket. In HTML
and JSX, the tags count too, and `M-;` uses the comment syntax of the place, such as `//` in a script. In
Python, a line that ends with `:` counts as an opening bracket, and only `S-TAB` ends the block. In Python
and in a file without a plugin, `TAB` inserts one unit. The unit is the one that the file already uses, or
else the unit of its plugin, or four spaces.

When another program changes an open file, the editor loads the new version, as one undo step. A file with
unsaved changes is not touched. The minibuffer shows a warning, and the next save asks before it overwrites
the file. `M-x revert-file` discards the unsaved changes and loads the version on the disk. The text of a
deleted file stays open, and the editor asks before you close it. `C-x C-s` creates the file again, but
`C-x s` leaves it deleted.

Keys that you type while a file opens go to that file, and `C-g` cancels the opening. A file can have up to
256 MB, and its path must be UTF-8.

A save writes a new file and then replaces the old one, so a crash leaves either the old version or the new
one. The editor writes into the old file instead if the file has hard links or another owner that would
change, or if the folder does not allow a new file.

### Panes

| Key | Action |
|:--|:--|
| `C-x 2`, `C-x 3` | Divide the pane into two panes, below each other or side by side |
| `C-x o` | Go to the next pane |
| `C-x 0`, `C-x 1` | Close the pane, or all other panes |
| `C-x +` | Make all panes equally large |

Each pane has its own cursor and scroll position, also if two panes show the same file. A click moves the
cursor to a pane, and the mouse wheel scrolls the pane below the mouse. The mouse also moves the border
between two panes. A split needs room for 3 rows and 20 letters in each part.

The pane below the files shows the terminal, `*help*`, `*Completions*`, `*trust*`, a preview or the changes of
a commit. In the terminal, `C-x 0` closes only the pane, and `C-x t` shows it again with its running program.
All others are read-only. The keys for movement, the mark, `M-w` and the mouse
work in them as in a file, and `q` closes them. `*help*`, `*trust*` and a list with few entries make the pane
lower.

`C-x C-j` shows the output of the terminal in the same way, with up to 10,000 lines above the screen. The
mouse wheel opens it too, and returns to the shell after the last line. The shell runs on in the meantime,
but new output does not change the text. A click or `RET` on a file and line, such as `main.rs:10`, opens
the file.

### The last session

`M-x restore-session` opens the files and the folders of the last session in the same panes, with their
cursors and scroll positions. It works at any time, and your open files stay open. A file that no longer
exists loses its pane. The terminal and the views of plugins do not come back. If you had more than
one window, you get the one that you used last.

The session is in `~/.local/share/text-editor/last-session.json`, and only your user can read it.

### After a crash

The editor writes each change to a journal, so a crash does not lose unsaved text. The next start asks
whether to open the files with unsaved changes, and `C-c y` opens them. Nothing changes on the disk until you
save, and `M-x revert-file` discards the recovered changes. After `C-c n`, `M-x recover-files` opens the files
later. This also works for `*scratch*`. If the computer itself crashes, the changes of the last five seconds
can be missing.

If only the host crashes, a new one starts and opens your files again, with their unsaved changes. The
terminal and the running plugins close. If a host ends within ten seconds, the next save, opened file or
search in the project starts a new one.

The undo steps of a file are in the journal too, so `C-/` continues to work after a restart. If you close a
file and discard its unsaved changes, a redo brings them back the next time.

The journal is in `~/.local/share/text-editor/journal`, and only your user can read it. It also contains text
that you have typed and deleted again. The editor deletes the journal of a file 30 days after the last change
of the file. Unsaved changes stay until you open the file again.

## Search

A search moves the cursor to the next match while you type. It marks every match and shows their number
in the minibuffer. An uppercase letter in the input makes it case-sensitive. The prompt has these keys:

| Key | Action |
|:--|:--|
| `C-s`, `C-r` | Go to the next or the previous match. If the input is empty, repeat the last search |
| `C-w` | Add the rest of the word at the cursor to the input |
| `M-r` | Switch between plain text and a regular expression |
| `RET` | End the search at the match. In a file, `M-,` then returns to its start |
| `C-g`, `ESC` | End the search and return to its start |

The key of any other command, such as `C-n`, ends the search at the match and then runs the command. After
`C-SPC`, a search extends the selection. It works in files, folders and the read-only panes, and finds words
that a pane splits at its edge.

### Replace

`M-%` replaces a text in the file, or in the selection if there is one. It asks for the old text like a search.
After `RET`, it asks for the new text, and each match shows both texts while you type. The file changes only with
these keys:

| Key | Action |
|:--|:--|
| `RET` | Replace the match at the cursor, and go to the next one |
| `C-RET` | Replace all matches that are left. One `C-/` undoes this |
| `C-s`, `C-r` | Go to the next or the previous match without a change |
| `M-k` | Leave the match out, so that `C-RET` does not replace it |
| `C-g`, `ESC` | End, and return to the start. The replaced matches stay replaced |

During a search, `M-%` replaces its matches. If both texts are lowercase, the new text takes over the capital
letters of each match, so `Foo` becomes `Bar`. In a regular expression, `$1` or `\1` in the new text is the first
group, and `\n` is a line break. In a folder, `C-x C-q` makes the file names editable first.

`C-x p r` does the same in the files of the project. It [searches the project](#search-a-project) first, and
`*search*` then shows both texts of each match. During `C-x p g`, `M-%` continues with this. One `C-/` in
`*search*` undoes the replacement in all files, and `C-x C-s` there saves them.

### Find a file

`C-x p f` finds a file of the project from some letters of its path, in their order. For
`window/src/editor.rs`, `winedi` is enough. A space starts a new word, and the words can have any order, as
in `editor win`. An uppercase letter fits only itself.

The minibuffer shows the best match, and `RET` opens it. `TAB` completes the name or lists the matches.
Without an input, the files that were open last come first.

The project is the nearest folder with a `.git`, or else the nearest one with a build file such as
`Cargo.toml`. Without either, it is the folder of the file. The list leaves out the files that Git ignores,
and `M-i` adds them.

### Search a project

`C-x p g` searches the files of the project while you type, with their unsaved changes. The lines with
matches are in `*search*`, a pane below the file. The path of each file is above its lines, and the numbers
are those of the file. `RET` closes the prompt, and `C-g` also closes the pane.

| Key in the prompt | Action |
|:--|:--|
| `C-s`, `C-r` | Go to the next or the previous match |
| `M-r` | Search for a regular expression |
| `M-i` | Add the files that Git ignores |

You can edit the lines in `*search*`. The edit also changes the file, which stays unsaved, and an edit in
the file changes the line in `*search*`. One `C-/` undoes the edit in both. If you delete a line in the file,
its line in `*search*` is empty until you undo this in the file. If the file has changed on the disk since the
search, the editor undoes the edit and tells you.

In `*search*`, `RET` opens the file at the line of the cursor, `C-x C-s` saves all its files, and
`M-x revert-file` searches again. A search ends after 5,000 lines, and the number of matches then has a `+`.
If you save while files still open for their edits, the save waits for them.

## Folders

Without a path, the editor starts in `*scratch*`. With the path of a folder, such as `text-editor .`, it
starts with a listing. A listing opens in the current pane and has the keys of `dired`:

| Key | Action |
|:--|:--|
| `RET`, `^`, `q` | Open the file or the folder, list the parent folder, or go back to the last file |
| `i`, `TAB` | Expand or collapse the folder in place |
| `C-o` | Preview the file at the cursor in the pane below, or close the preview. It follows the cursor |
| `g`, `s` | Refresh the listing, or sort by name, date or size |
| `(`, `C-x M-o` | Show all columns of `ls -l`, or hide the files that Git ignores |
| `m`, `u`, `DEL` | Mark the file, remove its mark, or remove the mark of the file above |
| `U`, `t`, `* /` | Remove all marks, invert the marks, or mark all folders |
| `C`, `R`, `D` | Copy, move or rename, or delete the marked files, or else the file at the cursor |
| `d`, `x` | Flag the file with `D` for deletion, or delete the flagged files |
| `+` | Create a folder |
| `C-x C-q` | Edit the file names as text. `C-c C-c` shows the renames, and a second `C-c C-c` applies them. `C-c C-k` cancels |
| `C-/` | Undo marks and edited names, and then the last file operation in this listing |

Before files are copied, moved or deleted, each line shows the new path of its file or `recycle bin`, and
the minibuffer asks for confirmation. An operation never overwrites an existing file. Copies run in the
background. If you close a listing with edited names, the editor asks first.

Deleted files go to the recycle bin of the system, and one `C-/` restores all of them. On a system without
a recycle bin, the editor deletes nothing and shows a message. A move to another disk copies the file and
moves the original to the recycle bin.

The letters after a file name are the status codes of `git status`. Ignored files are gray. The code of a
submodule does not show changes in its files. The preview of `C-o` has the colors of the code. It does not
open the file, so it is read-only and does not start a language server.

## Git

`C-x g` opens `*git*` for the repository of the file or the listing. It shows the branch with its last
commit, the upstream branch with the number of commits ahead and behind, and the untracked, unstaged and
staged files:

```text
Head:     main  Add the list of words
Upstream: origin/main  1 ahead

Unstaged changes (2)
modified   src/count.rs
@@ -14,7 +14,8 @@ impl Count
 fn total(&self) -> usize {
-    self.words.len()
+    self.words.iter().sum()
 }
deleted    src/old.rs

Not pushed to origin/main (1)
4f1c2ab  main Add the list of words
```

| Key | Action |
|:--|:--|
| `n`, `p` | Go to the next or the previous file, block, stash, commit or folded section |
| `TAB` | Show the changes of the file, or hide them. On a block or a section, fold it |
| `s`, `u`, `k` | Stage the changes, take them out of the staged ones, or discard them |
| `C-/` | Bring back discarded changes, a deleted branch, or the changes in the last stash |
| `RET` | Open the file at the line of the cursor, or show the commit or the stash |
| `c c`, `c a` | Commit the staged changes, or change the last commit |
| `P` | Push the commits of the branch to a server |
| `f`, `F` | Fetch the new commits, or pull them into the branch |
| `b b` | Switch to another branch |
| `b c`, `b n` | Create a branch and switch to it, or only create it |
| `b m`, `b k` | Rename a branch, or delete one |
| `z z` | Move the changes into the stash |
| `z a`, `z p` | Apply the changes in the stash, and with `z p` also remove them there |
| `z k` | Drop the changes in the stash |
| `m m`, `m a` | Commit a merge that has stopped for a conflict, or abort it |
| `r r`, `r s`, `r a` | Continue a rebase that has stopped, skip its commit, or abort it |
| `l l` | List the commits of the branch |
| `C-c C-k` | Stop the push, the fetch or the pull |
| `$` | Show what Git and the server have written |
| `g`, `q` | Refresh the view, or go back to the last file |

`s`, `u` and `k` work on what the cursor is on, which is a file, a block or a section. With a selection, they
work on the selected lines, or on each selected file. A binary file, a submodule, a file with a conflict and
a file with a filter of the repository change only as a whole. If a file has changed since the view was read,
the key changes nothing and the view shows the new state.

Before `k` discards changes, the minibuffer names them and asks for confirmation. A new file goes to the
recycle bin. The editor keeps all discarded text for 30 days in `~/.local/share/text-editor/discarded`, as
patches and as copies of the files.

`C-/` brings the last discarded changes back, and the next `C-/` the ones before them. It asks first, unless
the discard was your last step. If the lines around the changes are different now, or a file exists again, it
changes nothing and tells you which file is the reason. The pane below then shows the path of the patch.

`c c` opens `*commit*` for the message, with the staged changes in the pane below it. `C-c C-c` commits, and
`C-c C-k` cancels. The text of a canceled message comes back with the next `c c`. The part of the first line
after 72 characters is gray.

If nothing is staged, `c c` offers to commit the changes of all tracked files. `c a` shows the message of the
last commit, and asks first if the commit is already on a server. If a hook stops the commit, the pane shows
its output.

`*git*` never runs code from the repository to show the changes. The first change waits until you
[trust the project](#trust), and a push, a fetch or a pull too.

### Push, fetch and pull

`P`, `f` and `F` open a question with options in the minibuffer, such as `Push main to origin/main (u) or
another branch (e)?`. A letter chooses an option at once, and `TAB` lists all of them with their help. `u` is
the upstream branch, `p` the branch with the same name on the remote for a push, and `e` asks for another one.
Without an upstream, `P` asks for the destination, and the branch follows it from then on.

If the server has commits that you do not have, a push fails and tells you to pull. After a fetch, `P f` can
push with force instead. A question names the branch and the number of commits that this removes. If someone has
pushed since your last fetch, it changes nothing. `main` and `master` never get a push with force.

`F` fetches the branch and moves yours forward. If both have new commits, the setting `pull.rebase` of Git
decides between a merge and a rebase. Without this setting, the editor asks. It also asks if only Git for
Windows has set it, which it does for every user. If the commits of both sides change the same lines, the pull
stops for you to [solve the conflicts](#conflicts).

A pull changes nothing if one of your changed files is in its way, or a file that Git does not track or
ignores. The message names these files.

You can continue to work during these steps, and the mode line of `*git*` shows the running one. Git never
asks for a password here. It uses your credential helper or the SSH agent, and if a password is missing, the
step fails with a message.

### Branches

`b b` lists the other branches with their last commits. The branch that you have left last is the first one, so
`b b RET` goes back to it. The list also has the branches on servers that you do not have yet. A switch to
one of them creates a local branch that follows it.

Your changes come along to the other branch. If some of them cannot move to it, the minibuffer offers to put
them into the [stash](#stash). If a file has unsaved text, it asks whether to save the text first. A switch never
replaces a file that Git does not track.

`b c` asks where the new branch starts, and then for its name. `RET` at the first question chooses the current
branch, or the commit at the cursor if there is one. `b k` deletes a branch at once if other branches have all
of its commits. If not, it tells you how many commits only this branch has, and asks first. `C-/` brings the
last deleted branch back.

### Stash

The stash keeps changes that you do not want to commit yet. `z z` asks for a message, moves the changes into
the stash, and leaves the files as in the last commit. If there are untracked files, it asks first whether they
move too. An empty message gets the name of the last commit.

*Stashes* in `*git*` lists what is in the stash, with the newest first. The section starts folded, and `RET`
on a line shows the changes in the pane below. `z a`, `z p` and `z k` work on the line of the cursor, and
elsewhere they ask with a list.

`z a` applies the changes and keeps them in the stash, and `z p` also removes them there. The staged changes
come back staged, unless they conflict with the ones that you have now. If another file is in the way, nothing
changes. After a conflict in the text, the changes stay in the stash until you drop them. `z k` and `k` drop
changes after a question. `C-/` takes the last `z z` or `z k` back.

### Conflicts

A merge or a rebase stops if both sides have changed the same lines. `*git*` then shows a line about it with
its keys, and the files with a conflict in red:

```text
Head:     detached at b6f04e1  Count the lines too
Rebasing: main  onto origin/main, commit 1 of 2, 22cd301 Add the list of words
          r r continues, r s skips the commit, r a aborts

Unstaged changes (1)
conflict   src/count.rs
```

`RET` on the file opens it at the first conflict. The file has both versions, one below the other, in two
colors and with the names of their branches in place of the marks of Git. The line with the cursor shows the
marks. `C-c m` asks which version stays, and one letter answers:

| Key | Action |
| --- | --- |
| `u` | Take the upper version |
| `l` | Take the lower version |
| `b` | Take both, the upper one first |
| `n`, `p` | Go to the next or the previous conflict |
| `C-g` | Close the question, for example to edit the lines yourself |

Each answer moves to the next conflict, and `C-/` undoes one answer. In a rebase, the upper version is the one
of the new base, and the lower one is from your commit.

After the last conflict, save the file and stage it in `*git*` with `s`. Then `m m` opens the message of the
merge, or `r r` continues the rebase with its next commit.

`m a` and `r a` return to the state before the merge or the rebase, and `r s` leaves the commit out that has
the conflict. The keys also work for a cherry-pick or a revert that you have started in the terminal.

The question before them names the files that lose your changes. A rebase discards all changes in files that
Git tracks. A merge keeps the ones that are not staged, except in the files with a conflict. The editor keeps
a copy of your changes in these files for 30 days, and `C-/` brings them back. The copy also has the text that
a Git filter hides, such as the results in a notebook. If your changes do not fit to the file any more, nothing
changes, and a pane shows where the copy is.

### Commits

`*git*` lists the commits that you have not pushed yet, and the ones that the last fetch has found on the
server. `l l` opens `*git log*` with all commits of the branch, with their authors and dates. The names of
branches and tags are before the title of their commit.

| Key | Action |
|:--|:--|
| `n`, `p` | Go to the next or the previous commit |
| `RET` | Show the commit with its message and its changes in the pane below |
| `b c`, `b n` | Create a branch that starts at the commit |
| `+` | List twice as many commits. The first list has 256 |
| `g`, `q` | Read the commits again, or go back to `*git*` |

In the pane with a commit, `n` and `p` go to the next or the previous file or block, `TAB` folds it, and `q`
closes the pane. If you go back to the list with `C-x o`, the pane follows `n` and `p` there. A merge shows only
the changes that none of its parents has, such as the ones that solve a conflict.

## Window

The mode line below each pane is the one of Emacs, unless you select [another one](#mode-lines):

```text
U:**-  count.rs  Bot  (18,50)  Git:main  (Rust)  1 error  [rust-analyzer]
```

The first field is `U`, or `U(DOS)` for Windows line endings. `**` marks unsaved changes, `--` a file
without them, and `%%` a read-only file. After that come the file name, the scroll position, the line and
the column (both count from 1), the branch, the language, the number of errors, and the language servers.
A Python file has two of them, `[ty] [ruff]`.

In a narrow window, the mode line leaves out the fields that do not fit. The name, the number of errors
and a server with a problem get their room first.

| Language server | State |
|:--|:--|
| `[rust-analyzer]` | Ready |
| `[rust-analyzer: starting]` | Started, but not ready for requests |
| `[rust-analyzer: loading]` | Reading the project, so its results are incomplete |
| `[rust-analyzer: not running]` | Missing, or ended unexpectedly |
| `[rust-analyzer: not allowed]` | Off until you allow the program |
| `[rust-analyzer: not trusted]` | Off until you trust the project, for example with `trust-folder` |

On the left, `!` marks a line with an error or a warning. The minibuffer shows the one at the cursor, and
the number of the others on the line. `‹` and `›` mark a line that continues past the left or the right
edge. The bars on the right show the differences from the staged version, also for unsaved changes: green
for added lines, blue for changed lines, and a red mark for deleted lines. An untracked file does not have
bars.

In the arguments of a call, the minibuffer shows the signature of the function, with the current parameter in
bold. While you type an argument, the signature comes before an error on the line. When the cursor is on a
name, the minibuffer shows the type of the name instead.

The minibuffer at the bottom of the window reads the command and shows the best match behind it:

```text
M-x git-commit   C-x v c   Commits the staged changes.          1 of 2, TAB shows all
```

`RET` runs the match. `C-n`, `C-p` and the arrow keys select the next or the previous one. `TAB` completes
the common prefix. When there is nothing to complete, it opens `*Completions*`, which lists every match
with its keys and its description. A click selects a row there, and a second click runs it.

A message or a question that is too long for the minibuffer also uses the rows above it. The pane above has
fewer rows until the next key or the answer, and a low window shows the message shortened.

In a prompt for a path, such as `C-x C-f` or `C-x d`, `TAB` completes the name of a file or a folder, and
continues in the folder. Here `RET` uses exactly the path in the minibuffer, so `main` can be a new file
beside `main.rs`. `C-n` and `C-p` write the next or the previous name into the path. A name with a dot at its
start appears only after you type the dot.

`M-x` lists recent commands first. Their names are in `~/.local/share/text-editor/commands`, so the order
survives a restart. `M-x` also finds a command by its name in Emacs, such as `find-file` or `yank`, and
shows the name in this editor.

## Plugins

The editor does not include plugins. When you open a file whose plugin is not installed, the minibuffer
offers to install it. The editor contacts GitHub only after you answer yes, or when you install, update or
check a plugin yourself.

`M-x list-plugins` opens `*plugins*`, a list of all plugins with their versions, like `list-packages` in
Emacs. The page shows its keys above the list. They act on the plugin at the cursor. The list has the version
of each installed plugin, and after `g` also the newest one on GitHub.

| Key | Command | Action |
|:--|:--|:--|
| `i` | `install-plugin` | Downloads and installs the plugin |
| `U` | `update-plugins` | Checks for new versions, and asks before each update |
| `r` | `restore-plugin` | Restores the previous version |
| `d` | `remove-plugin` | Removes the plugin and its approvals, after a question |
| `l` | `load-plugin` | Loads a plugin from a file for one session |
| `g` | | Shows the newest version of each plugin on GitHub |
| `RET` | | Shows or hides the file types, programs, rights and commands of the plugin |

The commands also work without the list, and then ask for the name of the plugin. `select-theme` shows the
installed themes in the window, and keeps one. `select-mode-line` does the same for the mode lines.

The SHA-256 of each download is verified. The window stores plugins and their old versions in
`~/.local/share/text-editor/plugins` and sends them to the host, which downloads nothing.

The host asks before it runs a program for a plugin, and asks again when a new version needs another
program or other arguments. If you refuse, that lasts until you close the editor. Since the manifest names
the program without a path, it is never a program from the opened project, except the interpreter of a
project that you trust.

`load-plugin` takes a package or a WebAssembly file. The nearest `plugin.toml` in the folder of a WebAssembly
file or above it is its manifest. After a new build, `load-plugin` replaces the running code. With the
cursor on the plugin in `*plugins*`, the prompt already has its file. A plugin from a file uses the stored
files and secrets of the installed one, but needs its own approvals.

The plugin replaces the installed one until you close the editor or run `remove-plugin`. The approvals of
the installed plugin do not count for it, and it asks again after each change.

`--plugin` does the same at the start of the editor:

```sh
cargo xtask plugin pack rust out
text-editor --plugin out/rust-1.0.0.tar.gz src/main.rs
```

Each plugin has a source folder in `plugins`, with a manifest, `plugin.toml`, and the licenses of its
files. The manifest has the `id` and the `version` of the plugin, and in `interface` the compatible
versions of the plugin interface. `INTERFACE` in `crates/text-editor-plugin/src/manifest.rs` is the version
that this editor has. It installs the newest compatible release of a plugin. `text-editor-window` contains a
list of the plugins, so the editor can offer a plugin without an internet connection.

The code of a plugin is WebAssembly, so the same package works on Linux and on Windows. The editor refuses
a package with a script or a program for one operating system. `text-editor` and `text-editor-host` are the
only programs of the editor, and `xtask/tests/programs.rs` fails if the workspace gets another one.

A language plugin contains a tree-sitter grammar in WebAssembly. The Go, Python and Rust plugins also have
the names of their language servers, which you install yourself: `gopls`, `ty` and `ruff`, or
`rust-analyzer`. The plugins for HTML, for JavaScript, for TypeScript, and for TOML, JSON and YAML work
without a language server. If a server ends unexpectedly, it restarts at the next edit or save, at most 3
times in 10 minutes.

`extensions` has the files that the plugin is for, and `filenames` the whole names of others, such as
`Cargo.lock`. A whole name takes precedence over the extension of any plugin.

`comment` is the line comment prefix, or the start of a block comment that ends with `comment_end`.
`indent` is the indentation unit for files without indented lines, either one tab or 1 to 8 spaces. `block`
is the last character of a line before an indented block, for a language without brackets around its blocks.
With `block`, `block_text` can have the words at the end of a line before an indented text, and `item` the
sign of a list item. A new line in an item has the indentation of the text after the sign.

With `prose = true`, the editor wraps the long lines of the files. This field needs `interface = "^1.22"`. For
a file with a plugin, only this field counts, and not the name of the file, because a `CMakeLists.txt` is code.

`[grammar]` can be a list. Then `extensions` and `filenames` have the files that each grammar is for, and an
empty list of `extensions` stands for code inside another language. The query in `injections` finds such code,
for example the scripts and the styles in HTML. `tags = "html"` or `tags = "jsx"` adds the tags to the
indentation.

A grammar can have a `language`, the name in the mode line, and its own `comment`, `comment_end`, `indent`,
`block`, `block_text`, `item` and `prose` in place of those of the plugin. This is a part of the plugin for
TOML, JSON and YAML:

```toml
[[grammar]]
name = "yaml"
language = "YAML"
wasm = "yaml/tree-sitter-yaml.wasm"
highlights = "yaml.scm"
extensions = ["yaml", "yml", "cff"]
filenames = ["pixi.lock"]
comment = "#"
indent = "  "
block = ":"
block_text = ["|", ">"]
item = "-"
resume = true
```

Some grammars stop at a fault and leave the rest of the file without colors. With `resume = true`, the
highlighting starts again at the next line. These fields of a grammar, and `filenames`, `block_text` and
`item` of a plugin, need `interface = "^1.21"`.

A lock file has the version, the URL and the SHA-256 of each file from another project. The tests verify the
files against it, and `cargo xtask grammars fetch` downloads them again. If the URL is the one of a `.tgz`
archive, `member` is the path of the file in it. The size and the SHA-256 are always those of the file.

A plugin has one language server in `[server]`, or up to 4 in a list. The Python plugin has two:

```toml
[[server]]
program = "ty"
arguments = ["server"]
language = "python"
features = ["diagnostics", "completion", "definition", "hover", "rename"]
options = { untrustedWorkspace = true }
roots = ["pyproject.toml", ".git"]

[[server]]
program = "ruff"
arguments = ["server"]
language = "python"
features = ["diagnostics", "format"]
```

`features` limits what the editor uses from a server. If two servers have a feature, the first one
handles its requests. The diagnostics of all servers are shown together, but for the same range only those
of one server. `C-c a` lists the code actions of every server with `diagnostics`. The signature of a call is
part of `completion`. The references, symbols and syntax nodes are part of `definition`.

`options` has the `initializationOptions` for the start of the server, each `true` or `false`. The one above
prevents that `ty` runs `uv`, which you have not allowed. `roots` has the names of the files and folders that
mark the project folder.

A plugin with a grammar can also define test commands. The Go plugin has these:

```toml
[tests]
program = "go"
query = "tests.scm"
one = ["test", "-v", "-run", "^{name}$"]
all = ["test"]
```

The tree-sitter query captures each test as `@test` and its name as `@name`. `one` has the arguments that
run the test at the cursor, where `{name}` is the test name and `{file}` the file name. `all` has the
arguments that run every test in the folder of the file. With a `separator`, `{name}` also has the names of
the tests around it. The Python plugin has `::`, for a name such as `TestA::test_b`.

A plugin can also describe the interpreter of its language, so that `C-RET` runs code in the terminal. This
is a part of the Python plugin:

```toml
[interpreter]
program = "python"
linux = "python3"
names = ["python", "ipython", "bpython", "ptpython", "ptipython", "pypy"]
prompts = [">>> ", "In [{number}]: "]
continuations = ["... ", "...: "]
blocks = ["async", "class", "def", "for", "if", "try", "while", "with"]
unfinished = ["@"]
load = "exec(open({file}).read())"
```

| Field | Meaning |
|:--|:--|
| `program` | The program that starts if only the shell runs in the terminal. You allow it like a language server. The plugin does not use an environment without it, unless you select one |
| `linux` | The name of the program on Linux, if it has a number there |
| `names` | The programs that count as this interpreter while they run, such as `python` or `python3.14` |
| `prompts` | The prompts that accept new code, where `{number}` stands for a number |
| `continuations` | The prompts for the next line of incomplete code |
| `blocks` | The words that start a block, which an empty line ends |
| `unfinished` | The starts of a line that cannot run alone |
| `script` | The code that runs several lines at once. It contains `{text}`, `{path}` and `{line}` for the code, the path of its file and the number of lines before it |
| `load` | The input that runs the script from a temporary file, `{file}` |

`position` is the format of a file and a line in the errors of the language, such as
`'File "{file}", line {line}'`. The editor makes a link from each one in the terminal. It finds `file:line`
without this field.

A plugin can have a theme instead of a language. The Adwaita plugin has round panes with small gaps, and
the colors of libadwaita. The `modus` plugin has the shape of the plain look, and the colors of
`modus-operandi` and `modus-vivendi`, two themes that come with Emacs. Text in the colors of this plugin has
a contrast of at least 7:1 to the background. A program in the terminal has other colors.

`M-x select-theme` lists the installed themes, and the window shows the selected one while the prompt is
open. `RET` keeps it in `~/.config/text-editor/settings.toml`, and `C-g` returns to the old one. `plain` is
the look without a theme:

```toml
theme = "adwaita"
```

In the manifest, `theme` is the name of the theme file, which has the sizes in `[space]` and the colors of
the two versions in `[dark]` and `[light]`. `shadow` is the size of the shadow below the completion list,
and `glow` is the color of the light in the minibuffer while a question waits for an answer. A theme can
leave out both, and they need `interface = "^1.18"`.

The Bevel plugin has the look of NeXTSTEP: a gray plate, text in a sunken area, and raised mode lines. In
`[space]`, `edge` is the width of its edges, up to 3. `edge = { lit = "#e8e8e8", shaded = "#5a5a5a" }` in
`[dark]` and in `[light]` has the colors of the sides towards the light and away from it. A theme with an edge
needs `interface = "^1.19"`, and a `corner` and a `round` of 0. If a mode line is dark in the light version,
its text has the colors of the dark version, and the other way round.

With `icons = true`, a folder listing has an icon before each name, for folders, code, pictures, archives and
other files. A theme contains only data, and the editor draws it.

### Mode lines

A plugin can also replace the mode line. The `adwaita-mode-line` plugin has three, and `M-x select-mode-line`
shows each one in the window before `RET` keeps it:

| Mode line | Look |
|:--|:--|
| `status-bar` | A thin bar with a line between two fields, as in GNOME Builder |
| `header-bar` | The file name in the middle, as in GNOME Text Editor |
| `rounded-bar` | A bar with the shape of the current line, and the order of `nano-modeline` in Emacs |

They look right beside the Adwaita theme, but work with any theme and without one, because the colors are
those of the window. `plain` is the mode line of Emacs. The setting has the ID of the plugin and the name:

```toml
mode-line = "adwaita-mode-line/status-bar"
```

With the ID alone, the editor uses the default of the plugin, which is the first name in `mode-lines` of its
manifest.

The name, branch, language, place and scroll position are always visible, because you look for them at any
time. The other fields appear only when they matter:

| Field | Visible |
|:--|:--|
| `•` | With unsaved changes |
| `read-only` | If the file cannot be written |
| Errors and warnings | If there are any |
| Language server | Until it is ready, or if it does not run |
| `CRLF` | With Windows line endings |
| Texts and numbers of plugins | If a plugin has one |
| Help for the keys | In the active pane |

In a narrow window, the folder gets shorter and then disappears, and the other fields follow in the order of
`narrow`. The name only gets shorter.

A mode line is a file with data, and the editor draws it. This is a short one:

```toml
about = "The name and the place."
left = [
    [{ field = "changed", text = "*" }, { field = "name", bold = true }],
    [{ field = "errors", text = "{} errors", one = "1 error", tone = "error" }],
]
right = [[{ field = "place", text = "{line}:{column}" }]]
narrow = ["place"]
space = { height = 24, text = 12, gap = 18, near = 8 }
bar = { active = "bar", idle = "idle-bar" }
```

`left`, `center` and `right` have groups of fields. `gap` is the space between two groups, and `near` the one
inside a group. `text` contains the value as `{}`, and `one` is the string for the number 1. `tone` is
`text`, `quiet`, `accent`, `error` or `warning`, and `bar` names the background: `bar`, `idle-bar` or
`page`. These colors come from the theme. With `top = true` in `bar`, a line separates the bar from the
text, with `lines = true` also two groups, and with `inset = true` the bar has the shape of the current line.

The fields are `changed`, `read-only`, `name`, `folder`, `place`, `part`, `branch`, `language`, `errors`,
`warnings`, `servers`, `counts`, `line-ends`, `keys`, `notes` and `editing`. `part` is the scroll position,
`counts` has the numbers of the plugins, and `notes` their texts about the file. `editing` is the mode of a key
table, such as `<N>`, and stays empty with the usual keys.

### Key tables

A plugin can also have a key table, with modes that change the meaning of the keys. `M-x select-keys` lists
the installed ones, and `plain` stands for the usual keys. In the manifest, `keys` is the name of the file.
This is a part of a table for the keys of Vim:

```toml
[start]
file = "normal"
target = "operator"

[mode.normal]
tag = "<N>"
cursor = "block"
counts = true
keys = ["motions", "changes"]
after = ["line-motions"]

[set.motions]
"w" = "go word"
"f CHAR" = "go find"

[set.changes]
"d" = "delete"
"c" = ["change in change", "mode insert"]
"u" = "undo"
```

`[start]` has the first mode of a file, of a prompt and of other places. A mode has a text for the mode
line, a shape of the cursor and lists of sets. A listing or a view of a plugin has its own keys, which take
precedence over the sets in `after`. A set assigns each key sequence one step or a list of steps, where
`CHAR` is any character. `[names]` can add short names for commands, which `M-x` accepts, but not a name that
a command already has.

A step moves the cursor, selects a part of the text, changes the mode or runs a command of the editor. An
operator such as `delete` waits for a target in the mode of `target`. The editor interprets the table itself,
so a key never waits for a plugin. It refuses a table with a mistake, and names the line. `C-g` returns to
the first mode with any table.

No key of a table can answer a question, confirm a prompt or type into the terminal. A plugin with only a
table needs no approval, so this is left to the user, and `C-c y`, `C-c n` and `M-x` keep their meaning. The
same holds for the keys of a recorded macro. It ends at the first prompt, except for a search.

### Plugins with code

The code of a plugin adds commands and buffers to the editor. This is a part of the manifest of the Telegram
plugin:

```toml
[code]
wasm = "telegram.wasm"
stays = true
rights = ["network", "keyring", "downloads", "sound"]

[[command]]
name = "telegram"
help = "Lists the Telegram chats."

[[command]]
name = "telegram-attach"
help = "Attaches a file to the message. A JPEG, PNG or WebP file is sent as a picture."
views = ["telegram-chat"]
keys = ["C-c C-a"]
```

The name of a command is the ID of the plugin, or starts with it and a hyphen. `views` has the kinds of
buffers with the command and its keys. A command without `views` is available everywhere.

Another plugin works in the project of the current file, such as the one for Pixi:

```toml
[code]
wasm = "pixi.wasm"
programs = ["pixi"]

[[command]]
name = "pixi-run"
help = "Runs a task of the project in the terminal."
project = true
```

A command with `project = true` waits until you trust the project. The plugin can then read the files of the
project, but not a file outside it, also not through a link.

The plugin can also run the programs in `programs` there, after you allow them by their names. They get the
environment of the project, and run in the terminal or without one. A program without a terminal ends with
the plugin and with the host, also after a crash. On Linux, a process that starts its own session with
`setsid` continues. A program can do everything that you can do, so allow only what you know.

The kind `guide` is the list above the minibuffer with the keys that can follow an incomplete sequence,
such as `C-x`. A plugin with a command for `guide` gets these keys with their commands, and sends the
list. The editor closes the list as soon as the sequence ends, even if the plugin does not respond. This
needs no right, because the plugin gets only the names and the keys of commands, and never your text, a key
in a prompt or a key for the terminal.

The code cannot use anything of the system except what `rights` lists. The pane `*trust*` shows the list,
and the first command of the plugin waits until you allow it. A new version with more rights asks again.

| Right | Allows |
|:--|:--|
| `network` | Connections to other computers |
| `local` | Connections to programs on this computer, such as an SSH tunnel |
| `keyring` | Its own secrets in the keyring of the system |
| `downloads` | New files in the downloads folder |
| `sound` | The speakers and the microphone |
| `incoming` | Connections from other computers, and UDP together with `network` or `local` |
| `browser` | Its own pages in the browser, which can connect to other computers |

The host opens the connections of a plugin and encrypts them with TLS. It accepts the certificates that the
system trusts, and one other for each connection if you allow it in the plugin.

A plugin with `incoming` listens at a port from 1024 on. It gets addresses from strangers, so it can only
connect to the local network and to this computer if it also has `local`. A computer in the local network can
always connect to the plugin.

In the downloads folder, a plugin can use only the files and folders that it has created. A file that you
add to such a folder stays when the plugin deletes the folder. The host changes names that are not safe,
does not follow links, and keeps the last 500 MB of the disk free. A download never opens by itself.

A plugin with `browser` can open an HTML page or a PDF file of up to 16 MB, but only after you run one of its
commands or answer it. The editor stores the last 20 pages in a folder that only you can read, and removes
them when the window closes.

A plugin can also read a file that you select in one of its prompts, and the open files with an extension
that its manifest names. It can store up to 1024 files of 4 MB, and 256 MB together, in `plugin-data/ID` next
to the installed plugins. This needs no right, because the folder has only the data of the plugin itself. All
other files are closed to it.

This part of a manifest adds a command to Markdown files:

```toml
[code]
wasm = "words.wasm"
files = ["md"]

[[command]]
name = "words"
help = "Counts the words of a file."
files = true
keys = ["C-c C-c"]
```

The pane `*trust*` lists each extension like a right, such as `.md files`. After your answer, the plugin
gets the text of these files while they are open, with each change. The keys of such a command start with
`C-c`, so they do not hide the keys of the editor. With `project = true`, the command also gets the project
of the file. In a view of the plugin, it runs without the project.

With `edits = true`, the plugin can also change the text of these files, and `*trust*` shows `edits`. It can
do this only after one of its commands or an answer, and until your next key. `C-z` takes the change back.

A plugin can add blocks of lines and pictures below the lines of a file. A block moves with its line, and
does not become a part of the text. A block that is out of date has pale colors, and a folded one shows
only its number of lines. A plugin can also open a buffer in the pane below the file. `C-x o` moves the
cursor between them, and `q` closes the pane.

A plugin can also add buttons after the lines of a file. The manifest has the ones that are there before the
code starts:

```toml
[[button]]
files = ["md"]
line = '^# '
command = "words"
label = "Count"
icon = "start"
```

`line` is a regular expression, and each line that it finds gets the button. A click moves the cursor to the
end of the line and runs the command, as its key does there. `icon` is `start` or `stop`, and can be left
out. The code can put another button in the place of this one, such as `Stop`, until its work ends. A long
line continues below its button at the right edge of the window.

The code runs in a background process of the host, which starts with the first command of a plugin, or with
the first incomplete key sequence if the plugin has a command for `guide`. With `stays = true`, the plugin
and its connections continue after the window closes, and the next window connects to it again. Other
plugins end with the last window. The background process ends 5 seconds after its last window and plugin.

The host compiles the code at the first start of a new version, which can take five seconds for a large
plugin. It keeps the result, so each later start takes less than a second.

The crate `text-editor-interface` has the messages of the interface. The editor draws the buffers and
handles their keys, the cursor and the undo steps, so a plugin sends only text and pictures.

While its data loads, a view shows gray bars in the places of the texts, as in the lists of Telegram.
`skeleton::lines` returns these bars for the columns of a list. They need `interface = "^1.24"`. The editor
reserves the area of a picture that has not arrived. If the data does not arrive, the plugin replaces the
bars with the reason.

`cargo xtask plugin pack telegram out` builds the crate in `plugins/clients/telegram/code`, and adds the
licenses of its dependencies. The package does not contain the source. This requires `cargo install
cargo-about --features cli`.

A tag such as `rust-v1.0.0` tests, packs and releases one plugin. CI tests each change to the editor with
the newest compatible release of each plugin. `tests/released.rs` in the host needs a sample for each file
extension of a plugin.

## Environments

Language servers, test programs and new terminals use the environment of the project, also in a project
without Python. It is the first of these:

1. The environment that you have selected
2. A Pixi environment in `.pixi/envs`, with `default` before the others
3. `.venv`

The editor looks for them in the project folder, and then in its parent folders up to the one with `.git`.
Programs that the environment does not have come from `PATH`. The scripts that an environment runs at its
activation do not run.

`M-x select-environment` lists the environments of the project, and accepts any other folder too. The host
stores the selection in `~/.local/share/text-editor/environments.json`.

## Python

The Python plugin uses `ty` for types, completion, definitions, documentation and rename, and `ruff` for
lint rules and formatting. `C-c t` and `C-c T` run `pytest`, and `C-RET` runs code. All of them use the
environment of the project.

`C-RET` runs the selection. Without one, it runs the cell between two `# %%` lines, or else the line at the
cursor. If only the shell runs in the terminal, the Python of the project starts first. While Python is
busy, the code waits.

A single line is typed at the prompt. Longer code runs from a temporary file, but its errors have the line
numbers of the open file. `M-g l` or a click opens a line of a traceback.

## Pixi

`M-x install-plugin` installs the plugin `pixi`, for projects with a `pixi.toml`, or with a `pyproject.toml`
that has a table `[tool.pixi]`. It needs the program `pixi`. The commands work from each file and folder of
the project:

| Command | Action |
|:--|:--|
| `pixi-run` | Run a task in the terminal. The prompt lists the tasks of all environments, and asks for their arguments |
| `pixi-packages` | List the packages of an environment with their versions in `*packages*`, with those of the manifest first. The lines above the list explain its keys |
| `pixi-add` | Add a package. The prompt searches the channels of the project, and `NAME from PyPI` adds a Python package |
| `pixi-remove`, `pixi-update` | Remove a package, or update one or all of them |
| `pixi-install` | Install an environment, or update it to the lock file |

Each change runs in the terminal, where `C-c` stops it. Before Pixi installs an environment for the first
time, the editor asks once for each project.

The list of packages starts with those that the manifest names. The environments are the same as in
`M-x select-environment`, and the one in use is the first in each prompt.

## EndNote

`M-x install-plugin` installs the plugin `endnote`. It cites the references of an EndNote library in `qmd`
and `md` files. It reads the library without EndNote, and never changes it.

The first command needs the folder with the library, such as `Papers.enl` and `Papers.Data`. The plugin can
read this folder from then on, until you remove the plugin. `M-x endnote-library` selects another one. The
plugin reads libraries with an SQLite database, which newer versions of EndNote create. For an older one,
export the references as XML or RIS into a folder and select that folder.

`M-x endnote` lists the references:

| Key | Action |
|:--|:--|
| `RET` | Show all fields of the reference |
| `o` | Open its PDF in the browser |
| `/` | Filter by author, year, title or journal |
| `s` | Sort by the next column |
| `g` | Read the library again |

`C-c [` cites a reference at the cursor. Inside a citation, the new key joins it, as in
`[@garcia2019growth; @osei2011dunes]`. The entry goes into the `.bib` file in the header of the document, or
in `_quarto.yml`:

```yaml
---
bibliography: references.bib
---
```

The `.bib` file opens behind the document, and you save it yourself. This needs your trust in the project.
A reference keeps its key. It comes from the `.bib` file or the label field of the library, or else from
the author, the year and a word of the title.

`M-x endnote-check` lists references with the same DOI or with similar titles in the same year, and those
without a necessary field for their type.

EndNote can be open at the same time. The list says when the newest changes can be missing.

## GitHub

`M-x install-plugin` installs the plugin `github`. It shows the pull requests, the issues and the CI runs of
a repository on GitHub. For a project, it reads the repository from the remote `upstream` or `origin` in
`.git/config`. `github-repository` opens any other one.

| Command | Action |
|:--|:--|
| `github-pull-requests`, `github-issues`, `github-runs` | List the pull requests, the issues or the CI runs of the project |
| `github-watch` | Report the end of the CI runs of the current branch |
| `github-repository` | List the pull requests of another repository |
| `github-sign-in`, `github-sign-out` | Add a token, or delete it from this computer |

Each view names its keys at the top. The list `*github*` has these:

| Key | Action |
|:--|:--|
| `RET` | Open the entry at the cursor |
| `p`, `i`, `r` | Change to the pull requests, the issues or the CI runs |
| `s` | Change between open, closed and all entries, or between all and failed CI runs |
| `/` | Search, with the [syntax of GitHub](https://docs.github.com/en/search-github/searching-on-github/searching-issues-and-pull-requests) |
| `#` | Open an issue or a pull request by its number |
| `+` | Write a new issue |
| `m` | Add the next entries |
| `g` | Read the list again |
| `b` | Open the page in the browser |
| `w` | Report the end of the CI run |

An issue or a pull request opens in its own buffer, with all comments, reviews and remarks on lines by time.
`C-c C-c` sends the text after `>` as a comment, and `S-RET` starts a new line in it. `C-c C-k` closes the
issue or opens it again, after a question. For a pull request, `C-c C-d` shows its changes, and `C-c C-r` its
CI runs.

A CI run lists its jobs, and the steps that run or have failed. `RET` on a job opens its log at the first
error, and `n` and `p` move to the next and the previous one. `R` runs the failed jobs again, and `k` cancels
the run, both after a question. A visible run stays current until its end.

Without a token, GitHub allows 60 requests in an hour, and only for public repositories. Comments and other
changes, the logs of CI jobs and private repositories need a token. `github-sign-in` can open the page that
creates one, with only the rights that the plugin uses. GitHub limits such a token to your own repositories
for changes, so comments in the repositories of other people need the other kind. The token is in the keyring
of the system, and the plugin sends it only to `api.github.com`.

The plugin does not create or merge pull requests, and it does not support GitHub Enterprise Server.

## HTTP

`M-x install-plugin` installs the plugin `http`. It sends the requests in a file with the extension `http` or
`rest`, and shows each response below its request. The response is not part of the file. The format is the
common part of the REST Client of Visual Studio Code and the HTTP Client of JetBrains:

    @host = https://api.example.com

    ### Log in
    # @name login
    POST {{host}}/login
    Content-Type: application/json

    {"user": "ada", "password": "{{password}}"}

    ### Read the profile
    GET {{host}}/me
    Authorization: Bearer {{login.response.body.$.token}}

| Key | Action |
|:--|:--|
| `C-c C-c` | Send the request at the cursor |
| `C-c C-i` | Stop the request at the cursor, or else every running request of the file |
| `C-c C-f` | Fold the response, or show it again |
| `C-c C-o` | Open the whole response with its headers in `*response*` |

Each request has a button after its first line. `Send` does the same as `C-c C-c`, and `Stop` the same as
`C-c C-i`. Requests are only sent on a key or a click. The first one in a project needs your trust in it.

The first line of a response has the status, the time and the size. JSON is indented. A long body shows its
first 20 lines. A response turns pale after a change of its request or of a variable in it. Redirects are
shown, not followed.

A variable without a value in the file gets it from a prompt. The prompt hides the value if the name contains
a word such as `password`, `token`, `secret` or `key`. The keyring can keep a hidden value, but only for the
server in the prompt. Responses and messages show `***` in its place. `M-x http-forget` removes the hidden
values of the request at the cursor. In an address, `{{%password}}` encodes characters such as `/` and `@`.

| Line | Meaning |
|:--|:--|
| `# @name login` | A name for `{{login.response.body.$.token}}` and `{{login.response.headers.ETag}}` |
| `# @prompt id Number of the item` | A prompt for `{{id}}` with this text |
| `# @timeout 5 s` | The maximum time, which is 60 seconds without this line |
| `# @note` | A confirmation before the request |
| `< ./body.json` | A file as the body. With `<@`, the file can have variables |

`{{$uuid}}`, `{{$timestamp}}` and `{{$randomInt 1 100}}` are new with each request. A body can have up to
8 MiB. The plugin ignores scripts, and does not support environment files, cookies, GraphQL, gRPC and
WebSocket.

## Studio

`M-x install-plugin` installs the plugin `studio`. It runs the Python cells of a Quarto document, and of a
script with `# %%` lines, in a Jupyter kernel. A result can have text, tables of `pandas` and `polars`, and
plots of `matplotlib` and `seaborn`. In a document it appears below its cell, and for a script in the pane
`*results*`. It is not part of the file. A long result shows its first 20 and its last 9 lines.

| Key | Action |
|:--|:--|
| `C-c C-c` | Run the cell at the cursor |
| `C-c C-b` | Run all cells with an outdated or missing result, in the order of the file |
| `C-c C-i` | Interrupt the running cell and remove the waiting ones, or stop a render, an installation or the loading of a table |
| `C-c C-f` | Fold the result of the cell, or show it again |
| `C-c C-v` | Compare the results for other values of the parameter at the cursor |
| `C-c C-w` | List the variables in `*variables*`. `RET` on a table shows its rows in `*table*` |
| `C-c C-z` | Open `*console*`, with a prompt for Python code in the same kernel |
| `C-c C-o` | Open the plot of the cell in the browser, or else the rendered page |
| `C-c C-e` | Render the document with Quarto |
| `RET` in a pane | Go to the cell of a result, or load the next rows of a table |

The long lines of a Quarto document are wrapped, also the ones in its cells. `M-x wrap-lines` switches this.

In a Quarto document, each Python cell has a button after its first line. `Run` does the same as `C-c C-c`.
On the running cell the button is `Stop`, which does the same as `C-c C-i`, so it also removes the waiting
cells. A waiting cell shows `Waiting` in this place.

Cells run only on a key or a click. After a change, a result turns pale if a new run could have a different
one. This includes the cells that use a changed name. The mode line shows `run` while a cell runs, and the
number of these results, such as `2 outdated`.

The plugin finds the names in the code, so it does not notice a change that only a function makes, such as
`shuffle(rows)`. It includes the common methods and settings that change a value, such as `append`, `fit`
and `np.random.seed`. Code such as `total.append(1)` changes `total` again with each run. After a second
run, the result of its cell is outdated, and `C-c C-b` first runs the cell that makes `total`. A second
`fit` counts as a new start, but some libraries continue the training.

A parameter is a line such as `limit = 30`. `C-c C-v` prompts for other values, such as `10, 40`. The cells
that depend on the parameter run once for each value, after the cells that make the values which they
change. `*compare*` shows the results next to each other, with the changed numbers in bold and in color.
The document stays the same, and the kernel has the value of the document again at the end.

A table loads 1,000 rows at a time, up to 8 MiB. `*variables*` lists up to 2,000 names.

Interactive plots of `plotly` and `altair` do not appear in the window. `C-c C-o` opens them in the
browser, where `altair` downloads its library from the internet.

A render starts a new Python and runs all cells, so it does not use the values of the kernel. The
minibuffer then names each cell with a result that differs from the one on the screen. Plots are not
compared. If the render fails, `*render*` shows the output of Quarto. `C-c C-o` opens a rendered PDF file,
and a rendered page if the document has `embed-resources: true`. Other pages need the files beside them,
which the browser does not get from the editor.

The kernel starts with the first cell, in the folder of the file, and ends when the file closes.
`M-x studio-restart` also ends it. Its Python is the one of the project, as for the Python plugin.
`M-x select-environment` changes the environment, and the next cell then starts a new kernel.

The kernel needs the package `ipykernel` 6.9 or later. If the environment of a project does not contain
the package, the minibuffer shows the command that adds it. The command runs after a yes, with `pixi`, `uv`,
`poetry` or `pip`, whichever the project uses. Then run the cell again. If the command
fails, `*install*` shows its output. The plugin never adds a package to the Python of the system.

## Trust

A project can contain code that runs without a command from you. A language server can run the build scripts
and macros of a project, and Git can run its hooks and filters. The environment of a project is also code.
The editor asks once for each project, before the first language server, test, Python code, staged file,
commit or command of a plugin that works in a project. Until you answer yes, you can read and edit the files,
which have colors. A listing of a folder and the bars for the differences never run code from a project.

The minibuffer shows the name of the project, and the pane `*trust*` its full path. If you refuse, that
lasts until you close the editor, or until you run a test or code, stage a file or commit.

A project starts at the nearest folder with a `.git`. Without one, it is the folder with the build file,
such as `Cargo.toml`, and a yes includes the subfolders. For a file without a project, a yes applies only
to its folder. The same is true for a repository in your home folder, because a yes would otherwise
include every download.

`M-x trust-folder` trusts a folder with all of its subfolders, such as the one with all of your projects.
The host stores the folders in `~/.local/share/text-editor/trusted`. To remove the trust in a folder,
delete its line and restart the editor.

## Telegram

`M-x install-plugin` installs the plugin `telegram`. `M-x telegram` then lists the private chats and groups
of a Telegram account in `*telegram*`. It does not show channels, secret chats and calls.

Telegram requires an `api_id` and an `api_hash` for each program. Create your own on
<https://my.telegram.org/apps>. The first `M-x telegram` then signs you in. The minibuffer has prompts for
both, for the phone number, for the code from Telegram, and for the password if the account has one. The
`api_hash` and the password appear as asterisks. `C-g` cancels the sign-in.

The keyring of the desktop on Linux, or the Credential Manager on Windows, stores the `api_id`, the
`api_hash` and the session key, and only on this computer. `M-x telegram-sign-out` ends the session and
deletes the key.

The connection stays when you close the editor, and the next window has the chats at once.
`M-x telegram-disconnect` ends it.

| Key | Action |
|:--|:--|
| `RET`, `n`, `p`, `q` in `*telegram*` | Open the chat, go to the next or the previous one, or close the list |
| `RET` in the input | Send the message with its attachment or recording |
| `S-RET`, `C-j` | Insert a line break |
| `RET` on a picture or file | Save it in the downloads folder |
| `RET` on a voice message | Play or stop it |
| `RET` on a reply | Go to the original message |
| `C-c C-a`, `C-c C-f` | Attach a file. `C-c C-f` also sends a picture as an unchanged file |
| `C-c C-v` | Record a voice message |
| `C-c C-r` | Reply to the message at the cursor. In the input, each repetition goes to an earlier message |
| `C-c C-e` | Change your message at the cursor, or in the input your last message |
| `C-c C-d` | Delete your message at the cursor for everyone in the chat |
| `C-c !` | React to the message at the cursor, or to the last one. The same reaction again removes it |
| `C-c C-k` | Remove the attachment, the recording or the reply, or cancel an edit or a transfer |

A typed letter always goes to the input at the end of the chat. `C-c C-a` sends JPEG, PNG and WebP files up
to 10 MB as pictures, which Telegram compresses. The text in the input is the caption of a file. A voice
message goes out without the text, which stays in the input.

A reply shows the start of its original above its text. The reactions are below a message, and your own one
has the color of the text. `C-c !` finds a reaction by its name, such as `heart`. All emoji have one color.

The editor never opens a downloaded file. A saved file gets a new name if one with the same name exists. On
Linux, sound requires PipeWire with its PulseAudio server, or PulseAudio.

A message counts as read when the window has the focus and the pane with the cursor shows the message. The
mode line shows the number of chats with new messages, without the muted ones.

## IRC

`M-x install-plugin` installs the plugin `irc`. The first `M-x irc` asks for a network: its name, the server,
your nick, and a login with a password if the network has one. `*irc*` then lists the networks with their
channels and conversations. Each of these has its own buffer.

The server can be a bouncer such as `soju` or `znc`, or an IRC server. For `soju`, one login is enough, and
all of its networks appear in the list. `znc` has a login for each network, such as `ada/libera`. Without a
bouncer, the client joins its channels again after each start.

| Key in `*irc*` | Action |
|:--|:--|
| `RET`, `n`, `p`, `q` | Open the chat, go to the next or the previous line, or close the list |
| `j` | Join a channel, or start a conversation with a person |
| `k` | Leave the channel, or remove the conversation from the list |
| `a`, `e`, `D` | Add, edit or remove a network |
| `c` | Connect the network, or close its connection |
| `t` | Trust the certificate of the server |

In a channel, `RET` sends the message, `S-RET` inserts a line break, and `TAB` completes a nick, a channel or
a command. These commands start with a slash: `/away`, `/back`, `/connect`, `/disconnect`, `/invite`, `/join`,
`/kick`, `/me`, `/mode`, `/msg`, `/names`, `/nick`, `/notice`, `/part`, `/query`, `/quit`, `/quote`, `/topic`
and `/whois`. Two slashes send a message that starts with one.

The connections use TLS unless you refuse it for a network. If the system does not trust the certificate of a
server, the list shows its fingerprint. Compare it with the one of your bouncer, and press `t` to trust only
this certificate.

The connections stay when you close the editor, and a bouncer then shows you as away. `M-x irc-disconnect`
ends them. After a lost connection, the client connects again after 4 seconds, and later every five
minutes. A message that was not sent returns to the input.

The mode line shows the number of chats with new private messages or with your nick. The names of the people
who join and leave are in one line between two messages. The client keeps the last 2000 messages of each chat
in memory and does not write them to the disk. Older messages come from the server if it stores them.

The networks are in `~/.local/share/text-editor/plugin-data/irc/networks.toml`, which you can also edit. The
plugin reads the file when it starts. The passwords are only in the keyring.

## BitTorrent

`M-x install-plugin` installs the plugin `bittorrent`. `M-x bittorrent` then lists the torrents in
`*bittorrent*`, with their progress, speeds, peers and state.

While a torrent is active, all of its peers and trackers see the IP address of this computer, and so does the
hash table.
The first torrent waits until you accept this. Each download then starts after another question, with the
name, the number of files and the size. For a magnet link, this question appears after other peers have sent
the names and sizes of the files. If you answer no, `RET` shows the files, where you can leave some of them
out, and `s` starts the download.

| Key | Action |
|:--|:--|
| `a`, `m` | Add a torrent file or a magnet link |
| `RET` | Show the files, the trackers and the peers. There, `RET` selects the file at the cursor or leaves it out |
| `t` in this view | Select all files, or none |
| `s` | Start or pause the torrent |
| `g` | Request more peers |
| `c` | Compare the files on the disk with the torrent |
| `d`, `D` | Remove the torrent from the list. `D` also deletes its files |
| `l`, `u` | Limit the speed of all downloads or uploads |
| `r` | Change the ratio at which a complete torrent stops |
| `n`, `p`, `q` | Go to the next or the previous line, or close the view |
| `Q` | Stop everything |

The files go into the downloads folder, and a torrent with several files into a folder of its own. A file has
the ending `.part` until it is complete. If the name exists already, the new file or folder gets a number.
`d` keeps the files, and `D` first asks with the name and the size. The client never opens a file.

After a download is complete, the torrent stays active for others until it has sent twice its size, a
ratio of 2.00. The upload has a limit of 500 kB/s. The lines below the list show the limits, and `r` and `u`
change them. An empty answer removes a limit.

The torrents continue when you close the editor, and the next window shows them again. The mode line has the
number of active torrents as `BitTorrent:2`. `Q` pauses all of them and ends the plugin, and the next
`M-x bittorrent` continues them. The same command continues them after a restart of the computer or a crash.
A crash loses at most the last 30 seconds of a download.

The client accepts connections at port 51413, or at another one if a program already uses it. It does not
change your router. More peers can connect if you forward the port there yourself.

The client finds peers through trackers, other peers and the hash table, which it uses only for torrents that
are not private. It supports torrents of version 1 and 2, but not magnet links with only a hash of version
2. uTP, encrypted connections to peers, UPnP and web seeds are missing. The client cannot reach a peer that
only accepts uTP or encryption.

## Spotify

`M-x install-plugin` installs the plugin `spotify`. `M-x spotify` then shows the track that plays on one of
your devices in `*spotify*`, with its album, progress and volume. The next tracks and your playlists are
below it. The plugin controls the Spotify app on that device through the Web API, and does not play music
itself. The commands need an account with Premium.

The full name of the plugin is Remote for Spotify. It is not a product of Spotify, and Spotify has not
approved it. The logo and the round corners of the album picture follow the
[design rules](https://developer.spotify.com/documentation/design) of Spotify. The license of the editor does
not cover the name and the logo, which are trademarks of Spotify AB.

Spotify requires an app for each program that uses the Web API. The first `M-x spotify` shows the steps for
your own one:

1. `o` opens <https://developer.spotify.com/dashboard>. Create an app there with the redirect URI
   `http://127.0.0.1:43821/callback`.
2. `i` stores the client ID of the app. The plugin does not need the client secret.
3. `s` opens the page of Spotify where you agree to the access. The browser then returns to the plugin.

If the last page of the browser does not open, copy its address and press `y`. This works also for a browser
on another computer. The sign-in lasts for 180 days, and Spotify then requires a new one.

| Key | Action |
|:--|:--|
| `SPC`, `>`, `<` | Play or pause, or go to the next or the previous track |
| `f`, `b`, `t` | Go 15 seconds forward or back, or to a time such as `1:30` |
| `+`, `-` | Change the volume by 5% |
| `d` | Continue on another device |
| `s`, `r` | Change the random order, or repeat everything, the track or nothing |
| `/` | Find a track, an album or a playlist |
| `RET` | Open the playlist, or the album of the track. In a list, `RET` plays from the track at the cursor |
| `a` | Add the track to the queue |
| `l` | Save the track in your library, or remove it from there after a question |
| `o` | Open Spotify with the track, the album or the playlist |
| `g`, `n`, `p`, `q` | Read everything again, go to the next or the previous line, or close the view |

`M-x spotify-toggle`, `M-x spotify-next` and `M-x spotify-previous` work from every file, without the view.
If no device is active, they offer a list of your devices.

The view requests the state every 10 seconds while it is visible and a track plays, and after each command.
While the view is hidden or nothing plays, only a command sends a request. After an answer that the limit for
requests is reached, the plugin waits for as long as Spotify requires, and the view shows the time. Spotify
does not share the tracks of the playlists that it makes itself, but `RET` on the name of such a list plays
it.

The plugin sends requests only to Spotify, and nobody else gets your data. The keyring of the desktop on
Linux, or the Credential Manager on Windows, stores the key for the account. The client ID is in the folder of
the plugin. `M-x spotify-sign-out` deletes the key. The app keeps its permission until you remove it on
<https://www.spotify.com/account/apps>. Each user needs an own app, or a place in the list of users of the
app.

## Which-key

`M-x install-plugin` installs the plugin `which-key`, which has the name of its model in Emacs. After a
pause of half a second in a key sequence, it lists the keys that can follow above the minibuffer. This is
the list for `C-x`:

```text
+  balance-panes        b  switch-file    o  other-pane       C-c  quit
0  close-pane           d  dired          p  2 keys           C-f  open-file
1  close-other-panes    g  git-status     s  save-all         C-j  dired-jump
2  split-below          h  select-all     t  open-terminal    C-s  save
3  split-right          k  close-file     v  2 keys           C-w  save-as
```

`2 keys` is the number of commands that start with `C-x v`. The list also has the keys of the current
listing or of the current buffer of a plugin. It takes at most a quarter of the window, and closes with the
last key of the sequence or with `C-g`. While it is open, it has these keys:

| Key | Action |
|:--|:--|
| `C-h n`, `C-h p` | Show the next or the previous page, if the list has more than one |
| `C-h d` | Add the descriptions of the commands, or remove them |

## Vim

`M-x install-plugin` installs the plugin `vim`. `M-x select-keys` with `vim` then uses its keys in the whole
editor, also after the next start, and `plain` returns to the usual ones. The mode line shows the mode in
the way of Evil, such as `<N>`, `<I>` and `<V>`. The cursor is a block in normal mode, a thin bar in insert
mode, and a line below the text in replace mode or after an operator.

| Keys | Action |
|:--|:--|
| `h j k l`, `gj gk`, `w b e ge`, `W B E gE`, `0 ^ $ g_`, `\|`, `gg G`, `{ }`, `%`, `f F t T ; ,`, `[(`, `])` | Move the cursor |
| `d c y`, `> < =`, `gu gU g~`, `gc` | Operators, which take a movement or a text object. Twice, they take lines |
| `iw aw iW aW`, `ip ap`, `it at`, quotes and brackets | Text objects |
| `x X s S D C Y p P gp gP J gJ ~ r R` | Change the text |
| `i a I A o O` | Insert text |
| `v V C-v`, then `o O I A` | Select characters, lines or a block |
| `gv`, `gi` | Return to the last selection, or to the end of the last typed text |
| `m`, then `` ` `` or `'`, with a letter | Name a position and go to it. An uppercase letter works in all files |
| `C-o C-i` | Go back and forward through the jumps |
| `/ ? n N`, `* #` | Search, also after an operator |
| `C-d C-u`, `C-f C-b`, `C-e C-y`, `zt zz zb`, `H M L` | Scroll, or go to a visible line |
| `q` and `@` with a letter, `@@` | Record a macro and run it |
| `gd C-] C-t`, `K`, `]d` | Go to a definition and back, show the documentation, or go to the next error |
| `C-w w`, `ZZ`, `ZQ` | Go to the next pane, save and quit, or quit |
| `u`, `C-r`, `.` | Undo, redo, or repeat the last change |
| `"` and a letter | Use a register. `"_` drops the text, and `"+` is the clipboard |

`j` and `k` move by lines, and `gj` and `gk` by the rows of a wrapped line. A count works before the
movements, the changes and `@`. Sentences are missing, so `(`, `)`, `is` and `as` do nothing.

`:` opens `M-x`, which then also knows `w`, `wa`, `q`, `qa`, `wq`, `x`, `b`, `e` with or without a path, and
a line number. `:q!` still asks about unsaved changes. There is no `:s` and no other command of Vim after
`:`, so `M-x` lists the commands of the editor.

A search is the one of the editor. It takes the text as it is, and `M-r` in its prompt switches to a regular
expression. It ignores the case until you type an uppercase letter. `*` and `#` need the same case.

A macro contains keys. It ends when a movement is not possible, when a prompt or a question opens, or when
the terminal gets the keyboard focus. A search can be a part of it. It cannot answer a question, paste with
`C-y` or run code. After 100,000 keys or 5 seconds it ends too.

The clipboard is the unnamed register. In insert mode, `ESC` returns to normal mode, `C-o` runs one command,
`C-w` deletes a word, and `C-r` with a letter inserts a register. All other keys are those of the editor, so
`C-a`, `C-e`, `C-d` and `C-y` have their meaning in Emacs there. `C-x`, `C-c` and `M-x` work in each mode,
and `\` passes the next key sequence to the editor.

A prompt starts in insert mode. `ESC` leads to normal mode in the prompt, where `j` and `k` choose an answer,
and a second `ESC` closes it. The input of a chat starts in insert mode too. A question, a search and the
terminal do not have modes, so `C-x o` leaves the terminal.

In a listing, in `*git*`, in `*plugins*` and in a view of a plugin, these keys belong to Vim: `j`, `k`, `gg`,
`G`, `/`, `?`, `n`, `N`, `C-d`, `C-u`, `v`, `V`, `y`, `:`, `\` and counts. All other keys of the view stay,
so `d` still flags a file in `dired`. `gr` stands for its `g`, and `\` for each other key that it shares with
Vim, such as `\k` in `*git*`. The movements that the view does not use, such as `w`, work too. In `*git*`,
`V` selects lines, and `s` and `u` then stage them or take them out.

These differences from Vim are intended or known:

- A new line has the indentation of the editor, and the editor removes the spaces of an empty line.
- `p` with lines over a block puts them below the whole block. Vim puts them below its first line.
- `.` after a `p` over a selection puts the text again. Vim only deletes.
- A text object with a count that is too large does nothing. Vim still moves the cursor.
- `>` and `<` over a block shift whole lines.
- A tab, a wide character and an emoji count as one column.
- `C-d` with a count scrolls by as many lines once, and the next `C-d` by half a page again.
- `r` does not take `RET`.
- A count that would make a text larger than 256 MB, the largest file for the editor, inserts nothing.

## Use

This is a personal project, and it does not accept issues or pull requests. Fork it if you want to use or
change it.

## License

Apache License 2.0

The icons are from the [GNOME icon development kit](https://gitlab.gnome.org/Teams/Design/icon-development-kit),
which has the CC0 1.0 license. The two for `Run` and `Stop` are drawn for this editor. `cargo xtask icons`
creates the icon font from the SVG files in `crates/text-editor/icons`. The colors of the `modus` plugin are
from the [palettes of its model in Emacs](https://protesilaos.com/emacs/modus-themes-colors), which have the
same license.
