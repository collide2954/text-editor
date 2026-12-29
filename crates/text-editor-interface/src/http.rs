//! A client for HTTP/1.1. Each request has its own connection.
//!
//! [`send`] does the whole exchange through the editor. [`Request::write`] and [`Reader`] are for a
//! plugin that has its own connections.

use std::fmt;
use std::time::Duration;

use tokio::time::timeout;
pub use url::Url;

use crate::{Calls, Connection, Security};

/// The size of one part of a request in bytes.
const PART: usize = 256 * 1024;
/// The maximum size of the start of a response in bytes, without its body.
const LARGEST_HEAD: usize = 64 * 1024;
const MOST_HEADERS: usize = 128;
/// The maximum length of the line before a part of a body.
const LONGEST_SIZE: usize = 1024;

const DAMAGED: &str = "The response of the server is damaged";
const SHORT: &str = "The connection ended before the end of the response";

#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub url: Url,
    /// These headers take precedence over those that the client adds.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn new(method: &str, url: Url) -> Self {
        Self { method: method.to_owned(), url, headers: Vec::new(), body: Vec::new() }
    }

    #[must_use]
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    #[must_use]
    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    /// Returns the bytes for the server. The error is a reason for the user.
    pub fn write(&self) -> Result<Vec<u8>, String> {
        let Self { method, url, headers, body } = self;
        if !is_token(method) {
            return Err("The method of the request is not valid".into());
        }
        // A line break would start another header.
        let wrong = headers.iter().find(|(name, value)| {
            !is_token(name) || value.contains(|letter: char| letter.is_control() && letter != '\t')
        });
        if let Some((name, _)) = wrong {
            return Err(format!("The header {name:?} is not valid"));
        }
        let host = url.host_str().ok_or("The address does not name a server")?;
        let port = url.port().map_or_default(|port| format!(":{port}"));
        let query = url.query().map_or_default(|query| format!("?{query}"));
        let mut own = vec![
            ("Host", format!("{host}{port}")),
            ("User-Agent", "text-editor".into()),
            ("Accept", "*/*".into()),
            ("Accept-Encoding", "identity".into()),
            ("Connection", "close".into()),
        ];
        if !body.is_empty() || matches!(method.as_str(), "POST" | "PUT" | "PATCH") {
            own.push(("Content-Length", body.len().to_string()));
        }
        own.retain(|(name, _)| !headers.iter().any(|(other, _)| other.eq_ignore_ascii_case(name)));
        let own = own.iter().map(|(name, value)| (*name, value.as_str()));
        let headers = headers.iter().map(|(name, value)| (name.as_str(), value.as_str()));
        let mut text = format!("{method} {}{query} HTTP/1.1\r\n", url.path());
        for (name, value) in own.chain(headers) {
            text.extend([name, ": ", value, "\r\n"]);
        }
        text.push_str("\r\n");
        let mut bytes = text.into_bytes();
        bytes.extend_from_slice(body);
        Ok(bytes)
    }
}

impl fmt::Debug for Request {
    /// Leaves out everything that can contain a secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { method, url, headers, body } = self;
        let names: Vec<_> = headers.iter().map(|(name, _)| name).collect();
        write!(f, "Request({method} {:?}, {names:?}, {})", url.host_str(), body.len())
    }
}

/// Whether a text can be a method or the name of a header.
fn is_token(text: &str) -> bool {
    let is_part = |byte: u8| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte);
    !text.is_empty() && text.bytes().all(is_part)
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Response {
    pub code: u16,
    /// The text after the code, such as `Not Found`. Many servers leave it out.
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// Returns the first header with a name, in upper or lower case.
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut headers = self.headers.iter();
        let (_, value) = headers.find(|(other, _)| other.eq_ignore_ascii_case(name))?;
        Some(value)
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.code)
    }
}

impl fmt::Debug for Response {
    /// Leaves out everything that can contain a secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Response({} {:?}, {})", self.code, self.reason, self.body.len())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The time for the whole exchange.
    pub time: Duration,
    /// The maximum size of the body in bytes.
    pub body: usize,
}

/// Sends a request to its server, and returns the response. It does not follow a redirect. If the
/// caller drops the future, the connection closes. The error is a reason for the user.
pub async fn send(calls: &Calls, request: &Request, limits: Limits) -> Result<Response, String> {
    let bytes = request.write()?;
    let mut reader = Reader::new(&request.method, limits.body);
    let exchange = async {
        let mut connection = connect(calls, &request.url).await?;
        exchange(&mut connection, bytes, &mut reader).await
    };
    let result = timeout(limits.time, exchange).await;
    match result {
        Ok(result) => result.map(|()| reader.response),
        Err(_) if reader.has_data => Err("The response did not end in time".into()),
        Err(_) => Err("The server did not respond".into()),
    }
}

async fn connect<'a>(calls: &'a Calls, url: &Url) -> Result<Connection<'a>, String> {
    let security = match url.scheme() {
        "https" => Security::Tls { trusted: None },
        "http" => Security::Plain,
        scheme => return Err(format!("The scheme {scheme} of the address is not supported")),
    };
    let host = url.host_str().ok_or("The address does not name a server")?;
    let host = host.trim_matches(['[', ']']).to_owned();
    let port = url.port_or_known_default().ok_or("The address lacks a port")?;
    calls.connect(host, port, security).await
}

async fn exchange(
    connection: &mut Connection<'_>,
    bytes: Vec<u8>,
    reader: &mut Reader,
) -> Result<(), String> {
    let mut sent = Ok(());
    for part in bytes.chunks(PART) {
        sent = connection.send(part.to_vec()).await;
        // A server can refuse a large request before its end. Its response has the reason.
        if sent.is_err() {
            break;
        }
    }
    loop {
        match connection.receive().await {
            Ok(Some(data)) => {
                if reader.read(&data)? {
                    return Ok(());
                }
            }
            Ok(None) => return sent.and_then(|()| reader.check_end()),
            // Some servers close the connection without the end of the encryption.
            Err(reason) => return sent.and_then(|()| reader.check_end().map_err(|_| reason)),
        }
    }
}

/// The part of a response that follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    Head,
    /// The rest of a body with a known length.
    Rest(usize),
    /// The line with the size of the next part of the body.
    Size,
    /// The rest of a part with the line break after it.
    Part(usize),
    /// A body that ends with the connection.
    Open,
    Over,
}

/// Reads a response while its data arrives.
#[derive(Debug)]
pub struct Reader {
    /// Whether the response never has a body.
    is_head: bool,
    limit: usize,
    /// The data that is not a part of the response yet.
    waiting: Vec<u8>,
    next: Next,
    /// Whether any data has arrived.
    has_data: bool,
    response: Response,
}

impl Reader {
    /// Creates a reader for the response to a request with this method. `limit` is the maximum size
    /// of the body in bytes.
    pub fn new(method: &str, limit: usize) -> Self {
        let (waiting, response) = (Vec::new(), Response::default());
        Self {
            is_head: method == "HEAD",
            limit,
            waiting,
            next: Next::Head,
            has_data: false,
            response,
        }
    }

    /// Adds data from the server. Returns whether the response is complete.
    pub fn read(&mut self, data: &[u8]) -> Result<bool, String> {
        self.has_data |= !data.is_empty();
        self.waiting.extend_from_slice(data);
        let mut start = 0;
        while let Some(length) = self.step(start)? {
            start += length;
            if self.next == Next::Over {
                break;
            }
        }
        self.waiting.drain(..start);
        Ok(self.next == Next::Over)
    }

    /// Returns the response as soon as its headers are complete. Its body has the data until now.
    pub fn response(&self) -> Option<&Response> {
        (self.next != Next::Head).then_some(&self.response)
    }

    /// Returns the response after the end of the connection.
    pub fn end(self) -> Result<Response, String> {
        self.check_end().map(|()| self.response)
    }

    /// Checks that the response is complete if no more data follows.
    fn check_end(&self) -> Result<(), String> {
        let is_complete = matches!(self.next, Next::Open | Next::Over);
        if is_complete { Ok(()) } else { Err(SHORT.into()) }
    }

    /// Reads the next part, and returns its length, or `None` if data is missing.
    fn step(&mut self, start: usize) -> Result<Option<usize>, String> {
        let rest = &self.waiting[start..];
        match self.next {
            Next::Head => self.read_head(start),
            Next::Rest(length) | Next::Part(length) if rest.is_empty() && length > 0 => Ok(None),
            Next::Rest(length) => {
                let count = rest.len().min(length);
                self.response.body.extend_from_slice(&rest[..count]);
                self.next = if count == length { Next::Over } else { Next::Rest(length - count) };
                Ok(Some(count))
            }
            Next::Size => match httparse::parse_chunk_size(rest).map_err(|_| DAMAGED)? {
                httparse::Status::Complete((length, 0)) => {
                    self.next = Next::Over;
                    Ok(Some(length))
                }
                httparse::Status::Complete((length, size)) => {
                    let size = usize::try_from(size).map_err(|_| self.is_too_large())?;
                    self.check(size)?;
                    self.next = Next::Part(size + 2);
                    Ok(Some(length))
                }
                httparse::Status::Partial if rest.len() > LONGEST_SIZE => Err(DAMAGED.into()),
                httparse::Status::Partial => Ok(None),
            },
            Next::Part(length) => {
                let count = rest.len().min(length);
                // The last two bytes are the line break.
                let content = count.min(length.saturating_sub(2));
                self.response.body.extend_from_slice(&rest[..content]);
                self.next = if count == length { Next::Size } else { Next::Part(length - count) };
                Ok(Some(count))
            }
            Next::Open if rest.is_empty() => Ok(None),
            Next::Open => {
                let count = rest.len();
                self.check(count)?;
                self.response.body.extend_from_slice(&self.waiting[start..]);
                Ok(Some(count))
            }
            Next::Over => Ok(None),
        }
    }

    fn read_head(&mut self, start: usize) -> Result<Option<usize>, String> {
        let mut headers = [httparse::EMPTY_HEADER; MOST_HEADERS];
        let mut head = httparse::Response::new(&mut headers);
        let rest = &self.waiting[start..];
        let status = head.parse(rest).map_err(|_| DAMAGED)?;
        let httparse::Status::Complete(length) = status else {
            return if rest.len() > LARGEST_HEAD { Err(DAMAGED.into()) } else { Ok(None) };
        };
        let code = head.code.ok_or(DAMAGED)?;
        // The real response follows.
        if (100..200).contains(&code) {
            return Ok(Some(length));
        }
        let text = |value: &[u8]| String::from_utf8_lossy(value).trim().to_owned();
        self.response = Response {
            code,
            reason: head.reason.unwrap_or_default().to_owned(),
            headers: head
                .headers
                .iter()
                .map(|own| (own.name.to_owned(), text(own.value)))
                .collect(),
            body: Vec::new(),
        };
        self.next = self.body()?;
        Ok(Some(length))
    }

    /// Returns the form of the body.
    fn body(&self) -> Result<Next, String> {
        let response = &self.response;
        if self.is_head || matches!(response.code, 204 | 304) {
            return Ok(Next::Over);
        }
        let encoding = response.header("transfer-encoding").unwrap_or_default();
        if encoding.split(',').any(|encoding| encoding.trim().eq_ignore_ascii_case("chunked")) {
            return Ok(Next::Size);
        }
        let Some(length) = response.header("content-length") else { return Ok(Next::Open) };
        let length = length.parse().map_err(|_| DAMAGED)?;
        self.check(length)?;
        Ok(if length == 0 { Next::Over } else { Next::Rest(length) })
    }

    /// Checks the size of the body with `more` bytes.
    fn check(&self, more: usize) -> Result<(), String> {
        let size = self.response.body.len().checked_add(more);
        if size.is_some_and(|size| size <= self.limit) { Ok(()) } else { Err(self.is_too_large()) }
    }

    fn is_too_large(&self) -> String {
        let limit = crate::text::short(self.limit.try_into().unwrap_or(u64::MAX));
        format!("The response is larger than {limit} bytes")
    }
}
