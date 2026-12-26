//! The start of a plugin in WebAssembly.

use std::io;

use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::{FromPlugin, ToPlugin, exchange};

/// Connects to the editor. Its messages arrive as frames, and it accepts frames.
pub async fn connect() -> io::Result<TcpStream> {
    let mut arguments = std::env::args().skip(1);
    let (Some(address), Some(token)) = (arguments.next(), arguments.next()) else {
        return Err(io::Error::other("the editor did not start this"));
    };
    let mut stream = TcpStream::connect(address).await?;
    // Another program on this computer could connect too, but it does not know the token.
    stream.write_all(token.as_bytes()).await?;
    Ok(stream)
}

/// Connects to the editor, and runs the work of the plugin with [`exchange`].
pub fn run<W: Future<Output = ()>>(
    work: impl FnOnce(UnboundedReceiver<ToPlugin>, UnboundedSender<FromPlugin>) -> W,
) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    runtime.block_on(async {
        let (input, output) = connect().await?.into_split();
        exchange(input, output, work).await
    })
}

/// Exports a function as the program of the plugin. It returns a [`std::io::Result`], and the plugin
/// ends with it. This is only for the target `wasm32-wasip2`.
#[macro_export]
macro_rules! plugin {
    ($run:path) => {
        const _: () = {
            struct Plugin;

            impl $crate::wasip2::exports::cli::run::Guest for Plugin {
                fn run() -> Result<(), ()> {
                    $run().map_err(|error| eprintln!("{error}"))
                }
            }

            $crate::wasip2::cli::command::export!(Plugin);
        };
    };
}
