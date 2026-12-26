use std::io::{self, ErrorKind};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Returns the body of the frame for a message.
pub fn encode(message: &impl Serialize) -> io::Result<Vec<u8>> {
    postcard::to_stdvec(message).map_err(io::Error::other)
}

/// Reads a message from the body of its frame.
pub fn decode<T: DeserializeOwned>(body: &[u8]) -> io::Result<T> {
    postcard::from_bytes(body).map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
}

#[cfg(feature = "tokio")]
pub mod stream {
    use std::io::{self, ErrorKind};

    use serde::Serialize;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

    /// The maximum length of a frame in bytes. The largest one has a picture.
    pub const LONGEST_FRAME: usize = 64 * 1024 * 1024;

    /// Writes a message as one frame, which has the length of its body in front.
    pub async fn send(
        output: &mut (impl AsyncWrite + Unpin),
        message: &impl Serialize,
    ) -> io::Result<()> {
        let body = super::encode(message)?;
        if body.len() > LONGEST_FRAME {
            return Err(io::Error::new(ErrorKind::InvalidInput, "the message is too long"));
        }
        let length = u32::try_from(body.len()).map_err(io::Error::other)?;
        let frame = [&length.to_le_bytes()[..], &body].concat();
        output.write_all(&frame).await?;
        output.flush().await
    }

    /// Reads the body of the next frame, or `None` at the end of the stream. If the caller drops the
    /// future before its end, a part of a frame is lost.
    pub async fn receive(input: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Vec<u8>>> {
        let mut length = [0; 4];
        if input.read(&mut length[..1]).await? == 0 {
            return Ok(None);
        }
        input.read_exact(&mut length[1..]).await?;
        let length = u32::from_le_bytes(length) as usize;
        if length > LONGEST_FRAME {
            return Err(io::Error::new(ErrorKind::InvalidData, "the message is too long"));
        }
        let mut body = vec![0; length];
        input.read_exact(&mut body).await?;
        Ok(Some(body))
    }
}
