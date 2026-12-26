use std::io;

use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::{join, select};

use crate::{FromPlugin, ToPlugin, decode, receive, send};

/// Runs the work of a plugin with a queue for each direction. This ends with the work, or when the
/// editor closes the connection. All messages of the plugin until then are sent.
pub async fn exchange<W: Future<Output = ()>>(
    input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
    work: impl FnOnce(UnboundedReceiver<ToPlugin>, UnboundedSender<FromPlugin>) -> W,
) -> io::Result<()> {
    let (sender, messages) = unbounded_channel();
    let (editor, mut queue) = unbounded_channel();
    let read = async move {
        let mut input = BufReader::new(input);
        while let Some(body) = receive(&mut input).await? {
            let _ = sender.send(decode(&body)?);
        }
        Ok(())
    };
    let work = work(messages, editor);
    // The queue ends when this drops the work with its sender.
    let work = async move {
        select! {
            result = read => result,
            () = work => Ok(()),
        }
    };
    let write = async {
        while let Some(message) = queue.recv().await {
            send(&mut output, &message).await?;
        }
        Ok(())
    };
    let (read, written) = join!(work, write);
    read.and(written)
}
