//! The request to an HTTP tracker.

use std::time::Duration;

use bytes::Bytes;
use text_editor_interface::http::{Reader, Request, Response};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::time::timeout;
use url::Url;

use crate::address::Filter;
use crate::surroundings::Net;

/// The time for a connection, and for the whole request.
const CONNECT: Duration = Duration::from_secs(10);
const REQUEST: Duration = Duration::from_secs(40);
/// The number of addresses of a tracker that the client tries.
const MOST_ADDRESSES: usize = 3;
const MOST_REDIRECTS: usize = 5;
/// The largest answer of a tracker in bytes.
const LARGEST: usize = 1024 * 1024;
/// The size of the buffer for the answer in bytes.
const PART: usize = 16 * 1024;

const DAMAGED: &str = "The answer of the tracker is damaged";

/// Returns the answer of an HTTP tracker.
pub async fn get(net: &impl Net, filter: Filter, url: Url) -> Result<Bytes, String> {
    let request = follow(net, filter, url);
    timeout(REQUEST, request).await.unwrap_or_else(|_| Err("The tracker does not answer".into()))
}

async fn follow(net: &impl Net, filter: Filter, mut url: Url) -> Result<Bytes, String> {
    for _ in 0..MOST_REDIRECTS {
        let answer = ask(net, filter, &url).await?;
        let target = match (answer.code, answer.header("location")) {
            (200..=299, _) => return Ok(answer.body.into()),
            (301 | 302 | 303 | 307 | 308, Some(location)) => url.join(location).ok(),
            (code, _) => return Err(format!("The tracker answers with the error {code}")),
        };
        // The address can have a secret of the user, which stays encrypted.
        let is_safe = |target: &Url| {
            let scheme = target.scheme();
            scheme == "https" || (scheme == "http" && url.scheme() == "http")
        };
        url = target
            .filter(is_safe)
            .ok_or("The tracker names another address that is not allowed")?;
    }
    Err("The tracker names other addresses all the time".into())
}

async fn ask(net: &impl Net, filter: Filter, url: &Url) -> Result<Response, String> {
    let host = url.host_str().ok_or(DAMAGED)?;
    let port = url.port_or_known_default().ok_or(DAMAGED)?;
    if url.scheme() == "https" {
        let stream = timeout(CONNECT, net.secure(host.trim_matches(['[', ']']), port)).await;
        let mut stream = stream.map_err(|_| "The tracker does not answer")??;
        return exchange(&mut stream, url).await;
    }
    let addresses = net.resolve(host.trim_matches(['[', ']']), port).await?;
    let allowed = addresses.into_iter().filter(|address| filter.allows(*address));
    let mut error = "The address of the tracker is not allowed".to_owned();
    for address in allowed.take(MOST_ADDRESSES) {
        match timeout(CONNECT, net.connect(address)).await {
            Ok(Ok(mut stream)) => return exchange(&mut stream, url).await,
            Ok(Err(message)) => error = message,
            Err(_) => error = "The tracker does not answer".into(),
        }
    }
    Err(error)
}

async fn exchange(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    url: &Url,
) -> Result<Response, String> {
    let lost = |_| "The connection to the tracker was lost";
    let request = Request::new("GET", url.clone()).write()?;
    stream.write_all(&request).await.map_err(lost)?;
    stream.flush().await.map_err(lost)?;
    let mut reader = Reader::new("GET", LARGEST);
    let mut part = vec![0; PART];
    loop {
        // Some servers end the connection without the end of the encryption.
        let length = stream.read(&mut part).await.unwrap_or(0);
        let is_over = length == 0 || reader.read(&part[..length]).map_err(|_| DAMAGED)?;
        // Only the code and the location of another response have a meaning.
        if let Some(response) = reader.response().filter(|response| !response.is_success()) {
            return Ok(response.clone());
        }
        if is_over {
            return reader.end().map_err(|_| DAMAGED.into());
        }
    }
}
