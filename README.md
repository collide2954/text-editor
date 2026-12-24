# text-editor

An editor in Rust that keeps the keys, the minibuffer and the self-explaining help of Emacs. It has no
extension language. Languages and other extras are plugins in WebAssembly, and each one stands alone.

It is at an early stage. It opens files on this computer or in WSL. It has several cursors, an undo
tree, Rust colors, staging and commits, and a terminal. A language server gives the errors, the names
that can go on, definitions, documentation, new names and the usual form of a file. Search, panes,
settings and SSH are still missing.

| Crate | Work |
|:--|:--|
| `text-editor` | The window, drawn with iced |
| `text-editor-window` | The keys, the commands and the open file, without the drawing |
| `text-editor-text` | The text, its cursors and an undo tree |
| `text-editor-protocol` | The messages between the window and the host |
| `text-editor-host` | The program beside the files, which runs Git, language servers and shells |

## Build

`rustup` installs the right version of Rust and `rust-analyzer` from `rust-toolchain.toml`. The host
also needs a C compiler and `cmake`.

```sh
cargo test --workspace
cargo build --release
```

To edit files in WSL, build `text-editor-host` in the distribution and give its file to the window:

```sh
text-editor --wsl Fedora --host text-editor-host-linux project/src/main.rs
```

A save puts the file into the usual form of its language first. `--no-format` turns that off.

Scrolls, panes and lists move for about a tenth of a second, and not at all when the "Animation
effects" of Windows are off.

## Keys

The keys are those of Emacs, and `M-x` lists every command. These are new:

| Key | Work |
|:--|:--|
| `TAB`, `C-n`, `C-p` | In the list of names, take one or move. `TAB` then goes to the next argument |
| `C-x b`, `C-x k` | Go to another open file, or close the file |
| `C-x s` | Save every changed file |
| `C-x t`, `C-x o` | Open a terminal, or go between it and the file |
| `C-x v a`, `C-x v c` | Stage the file, or commit |
| `M-.`, `M-,` | Go to the definition of a name, or back |
| `C-h .` | Show the documentation of a name, until `q` |
| `C-c r` | Rename in every file |
| `C-c y`, `C-c n` | Let a plugin run its program, or not |
| `M-g n` | Go to the next error |
| `C-S-up`, `C-S-down` | Add a cursor |

## Plugins

A plugin is a folder in `plugins` with a `plugin.toml`. The Rust plugin has a tree-sitter grammar in
WebAssembly and names its language server. The host asks before it runs a program for a plugin.

Files from other projects have a lock with their version, address and SHA-256. The tests compare the
files with it, and `cargo xtask grammars fetch` downloads them again.
## Use

This editor is made for one person. It takes no issues or pull requests. Fork it if you want to use or
change it.

## License

Apache License 2.0