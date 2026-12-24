# text-editor

An editor in Rust that keeps the keys, the minibuffer and the self-explaining help of Emacs. It has no
extension language. Languages and other extras are plugins in WebAssembly, and each one stands alone.

It is not usable yet. The parts so far are the text, the messages between the window and the host, and
a host that opens and saves files.

| Crate | Work |
|:--|:--|
| `text-editor-text` | The text, its cursors and an undo tree |
| `text-editor-protocol` | The messages between the window and the host |
| `text-editor-host` | The program beside the files, on this computer, in WSL or over SSH |

## Build

```sh
cargo test --workspace
```

`rustup` installs the right version of Rust from `rust-toolchain.toml`.

## License

Apache License 2.0