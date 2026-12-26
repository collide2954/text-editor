//! The request to an HTTP tracker.

use std::time::Duration;

use bytes::{Buf as _, Bytes, BytesMut};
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
const MOST_HEADERS: usize = 64;

const DAMAGED: &str = "The answer of the tracker is damaged";

/// Returns the answer of an HTTP tracker.
pub async fn get(net: &impl Net, filter: Filter, url: Url) -> Result<Bytes, String> {
    let request = follow(net, filter, url);
    timeout(REQUEST, request).await.unwrap_or_else(|_| Err("The tracker does not answer".into()))
}

async fn follow(net: &impl Net, filter: Filter, mut url: Url) -> Result<Bytes, String> {
    for _ in 0..MOST_REDIRECTS {
        let answer = ask(net, filter, &url).await?;
        let target = match (answer.code, answer.location) {
            (200..=299, _) => return Ok(answer.body),
            (301 | 302 | 303 | 307 | 308, Some(location)) => url.join(&location).ok(),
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

async fn ask(net: &impl Net, filter: Filter, url: &Url) -> Result<Answer, String> {
    let host = url.host_str().ok_or(DAMAGED)?;
    let port = url.port_or_known_default().ok_or(DAMAGED)?;
    let request = request(url, host);
    if url.scheme() == "https" {
        let stream = timeout(CONNECT, net.secure(host.trim_matches(['[', ']']), port)).await;
        let mut stream = stream.map_err(|_| "The tracker does not answer")??;
        return exchange(&mut stream, &request).await;
    }
    let addresses = net.resolve(host.trim_matches(['[', ']']), port).await?;
    let allowed = addresses.into_iter().filter(|address| filter.allows(*address));
    let mut error = "The address of the tracker is not allowed".to_owned();
    for address in allowed.take(MOST_ADDRESSES) {
        match timeout(CONNECT, net.connect(address)).await {
            Ok(Ok(mut stream)) => return exchange(&mut stream, &request).await,
            Ok(Err(message)) => error = message,
            Err(_) => error = "The tracker does not answer".into(),
        }
    }
    Err(error)
}

fn request(url: &Url, host: &str) -> String {
    let query = url.query().map_or_default(|query| format!("?{query}"));
    let port = url.port().map_or_default(|port| format!(":{port}"));
    let path = url.path();
    format!(
        "GET {path}{query} HTTP/1.1\r\nHost: {host}{port}\r\nUser-Agent: text-editor\r\n\
         Accept-Encoding: identity\r\nConnection: close\r\n\r\n"
    )
}

#[derive(Debug, PartialEq, Eq)]
struct Answer {
    code: u16,
    location: Option<String>,
    body: Bytes,
}

async fn exchange(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    request: &str,
) -> Result<Answer, String> {
    let lost = |_| "The connection to the tracker was lost";
    stream.write_all(request.as_bytes()).await.map_err(lost)?;
    stream.flush().await.map_err(lost)?;
    let mut bytes = BytesMut::new();
    loop {
        // Some servers end the connection without the end of the encryption.
        let is_over = stream.read_buf(&mut bytes).await.unwrap_or(0) == 0;
        if let Some(answer) = read(&bytes, is_over)? {
            return Ok(answer);
        }
        if is_over || bytes.len() > LARGEST {
            return Err(DAMAGED.into());
        }
    }
}

/// Reads an answer. Returns `None` if a part is missing. `is_over` is whether nothing follows.
fn read(bytes: &[u8], is_over: bool) -> Result<Option<Answer>, String> {
    let mut headers = [httparse::EMPTY_HEADER; MOST_HEADERS];
    let mut head = httparse::Response::new(&mut headers);
    let status = head.parse(bytes).map_err(|_| DAMAGED)?;
    let httparse::Status::Complete(start) = status else { return Ok(None) };
    let code = head.code.ok_or(DAMAGED)?;
    let header = |name: &str| {
        let mut headers = head.headers.iter();
        let header = headers.find(|header| header.name.eq_ignore_ascii_case(name))?;
        str::from_utf8(header.value).ok().map(str::trim)
    };
    let location = header("location").map(ToOwned::to_owned);
    let rest = &bytes[start..];
    let is_chunked = header("transfer-encoding").is_some_and(|encoding| {
        encoding.to_ascii_lowercase().split(',').any(|encoding| encoding.trim() == "chunked")
    });
    let body = if !(200..=299).contains(&code) {
        // Only the code and the location have a meaning.
        Some(Bytes::new())
    } else if is_chunked {
        chunks(rest)?
    } else if let Some(length) = header("content-length") {
        let length: usize = length.parse().map_err(|_| DAMAGED)?;
        rest.get(..length).map(Bytes::copy_from_slice)
    } else {
        is_over.then(|| Bytes::copy_from_slice(rest))
    };
    Ok(body.map(|body| Answer { code, location, body }))
}

/// Joins the parts of an answer. Returns `None` if one is missing.
fn chunks(mut rest: &[u8]) -> Result<Option<Bytes>, String> {
    let mut body = BytesMut::new();
    loop {
        let size = httparse::parse_chunk_size(rest).map_err(|_| DAMAGED)?;
        let httparse::Status::Complete((start, size)) = size else { return Ok(None) };
        let size = usize::try_from(size).ok().filter(|size| *size <= LARGEST).ok_or(DAMAGED)?;
        if size == 0 {
            return Ok(Some(body.freeze()));
        }
        // Each part ends with an empty line.
        let Some(part) = rest.get(start..start + size + 2) else { return Ok(None) };
        body.extend_from_slice(&part[..size]);
        rest.advance(start + size + 2);
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn body(text: &str, is_over: bool) -> Option<String> {
        let answer = read(text.as_bytes(), is_over).unwrap()?;
        Some(String::from_utf8(answer.body.to_vec()).unwrap())
    }

    #[test]
    fn an_answer_ends_in_three_ways() {
        let length = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        let chunked =
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: Chunked\r\n\r\n3\r\nhel\r\n2;x=1\r\nlo\r\n0\r\n";
        let open = "HTTP/1.0 200 OK\r\n\r\nhello";
        for text in [length, chunked] {
            assert_eq!(body(text, false).as_deref(), Some("hello"));
            for end in 0..text.len() - 1 {
                assert_eq!(body(&text[..end], false), None, "{}", &text[..end]);
            }
        }
        assert_eq!(body(open, false), None);
        assert_eq!(body(open, true).as_deref(), Some("hello"));
    }

    #[test]
    fn a_damaged_answer_is_refused() {
        for text in [
            "<html>",
            "HTTP/1.1 200 OK\r\nContent-Length: -5\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nxyz\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffff\r\n",
        ] {
            assert_eq!(read(text.as_bytes(), false), Err(DAMAGED.to_owned()), "{text}");
        }
    }

    #[test]
    fn a_request_names_the_host() {
        let url = Url::parse("http://user:secret@a.example:81/b?c=%01").unwrap();
        let text = request(&url, url.host_str().unwrap());
        assert!(text.starts_with("GET /b?c=%01 HTTP/1.1\r\nHost: a.example:81\r\n"), "{text}");
        assert!(text.ends_with("\r\n\r\n"));
    }

    proptest! {
        #[test]
        fn no_answer_is_a_panic(bytes: Vec<u8>, is_over: bool) {
            let _ = read(&bytes, is_over);
            let start = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
            let _ = read(&[&start[..], &bytes].concat(), is_over);
        }
    }
}
