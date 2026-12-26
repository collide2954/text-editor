//! The address on this computer that the browser opens at the end of a sign-in.

use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::time::Duration;

use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use text_editor_interface::Secret;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::select;
use tokio::time::{sleep, timeout};

use crate::sign_in::{Attempt, PORT, Refusal};

/// The time for one connection. A browser can open some that it does not use.
const TIME: Duration = Duration::from_secs(10);
/// The maximum number of connections at the same time.
const MOST: usize = 8;
/// The maximum size of a request in bytes.
const LARGEST: usize = 16 * 1024;
const MOST_HEADERS: usize = 64;

/// Listens at an address that only programs on this computer can reach.
#[derive(Debug)]
pub struct Listener {
    listener: TcpListener,
    pub port: u16,
}

impl Listener {
    /// Listens at the usual port, or at another one if a program already uses it.
    pub async fn open() -> std::io::Result<Self> {
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)).await {
            Err(error) if error.kind() == ErrorKind::AddrInUse => {
                TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?
            }
            listener => listener?,
        };
        let port = listener.local_addr()?.port();
        Ok(Self { listener, port })
    }

    /// Waits for the request that belongs to the sign-in. The error is a reason for the user. Every other
    /// request gets an error, and changes nothing.
    pub async fn wait(&self, attempt: &Attempt) -> Result<Secret, String> {
        let mut requests = FuturesUnordered::new();
        loop {
            select! {
                connection = self.listener.accept(), if requests.len() < MOST => match connection {
                    Ok((stream, _)) => requests.push(timeout(TIME, serve(stream, attempt))),
                    // The connection has already ended.
                    Err(_) => sleep(Duration::from_millis(100)).await,
                },
                Some(Ok(Some(result))) = requests.next() => return result,
            }
        }
    }
}

/// Answers one request. Returns `None` if it does not belong to the sign-in.
async fn serve(mut stream: TcpStream, attempt: &Attempt) -> Option<Result<Secret, String>> {
    let target = target(&mut stream).await?;
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (&*target, None),
    };
    let (status, text, result) = match attempt.read_answer(path, query) {
        Ok(code) => {
            ("200 OK", "You can close this page and return to text-editor.", Some(Ok(code)))
        }
        Err(Refusal::Denied(reason)) => {
            ("200 OK", "text-editor is not signed in. You can close this page.", Some(Err(reason)))
        }
        Err(Refusal::Stranger) => {
            ("404 Not Found", "This address does not belong to a sign-in of text-editor.", None)
        }
    };
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain;charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    // The sign-in continues without the page.
    let _ = stream.write_all(answer.as_bytes()).await;
    let _ = stream.shutdown().await;
    result
}

/// Returns the path and the query of a request.
async fn target(stream: &mut TcpStream) -> Option<String> {
    let mut bytes = Vec::new();
    loop {
        if let Some(target) = read(&bytes)? {
            return Some(target);
        }
        let mut part = [0; 2048];
        let count = stream.read(&mut part).await.ok().filter(|count| *count > 0)?;
        bytes.extend_from_slice(&part[..count]);
    }
}

/// Reads the start of a request. Returns `Some(None)` if a part is missing, and `None` if it is not a
/// request for a page.
#[expect(clippy::option_option, reason = "the outer one is an error without a reason")]
fn read(bytes: &[u8]) -> Option<Option<String>> {
    let mut headers = [httparse::EMPTY_HEADER; MOST_HEADERS];
    let mut request = httparse::Request::new(&mut headers);
    match request.parse(bytes).ok()? {
        httparse::Status::Partial => (bytes.len() <= LARGEST).then_some(None),
        httparse::Status::Complete(_) if request.method == Some("GET") => {
            Some(request.path.map(str::to_owned))
        }
        httparse::Status::Complete(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    async fn ask(port: u16, request: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        answer
    }

    fn state(attempt: &Attempt) -> String {
        let page = attempt.page(&"https://a.example".parse().unwrap(), "id");
        let page = text_editor_interface::http::Url::parse(&page).unwrap();
        page.query_pairs().find(|(name, _)| name == "state").unwrap().1.into_owned()
    }

    #[tokio::test]
    async fn only_the_right_request_ends_the_wait() {
        let [listener, second] = [Listener::open().await.unwrap(), Listener::open().await.unwrap()];
        // The usual port has one owner, and the sign-in works with any other one.
        assert_ne!(listener.port, second.port);
        let (attempt, port) = (Attempt::new(second.port).unwrap(), second.port);
        let visits = async {
            // A connection without a request does not stop the others.
            let _idle = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
            for wrong in ["GET /favicon.ico", "GET /callback?code=a&state=b", "GET /callback"] {
                let answer = ask(port, &format!("{wrong} HTTP/1.1\r\nHost: a\r\n\r\n")).await;
                assert!(answer.starts_with("HTTP/1.1 404 "), "{answer}");
            }
            assert_eq!(ask(port, "POST /callback HTTP/1.1\r\n\r\n").await, "");
            let own = format!("GET /callback?code=c-1&state={} HTTP/1.1\r\n\r\n", state(&attempt));
            ask(port, &own).await
        };
        let (code, answer) = tokio::join!(second.wait(&attempt), visits);
        assert_eq!(code, Ok(Secret("c-1".into())));
        assert!(answer.ends_with("You can close this page and return to text-editor."), "{answer}");
        assert!(!answer.contains("c-1"));
    }

    #[tokio::test]
    async fn a_refusal_of_the_user_ends_the_wait() {
        let listener = Listener::open().await.unwrap();
        let attempt = Attempt::new(listener.port).unwrap();
        let query = format!("error=access_denied&state={}", state(&attempt));
        let request = format!("GET /callback?{query} HTTP/1.1\r\n\r\n");
        let (code, _) = tokio::join!(listener.wait(&attempt), ask(listener.port, &request));
        assert_eq!(code.unwrap_err(), "You did not allow the access to your account");
    }

    proptest! {
        #[test]
        fn no_request_is_a_panic(bytes: Vec<u8>) {
            let _ = read(&bytes);
            let _ = read(&[b"GET /callback", &bytes[..]].concat());
        }
    }
}
