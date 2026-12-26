//! The lines for a response, in the block below its request and in the pane.

use std::borrow::Cow;
use std::rc::Rc;
use std::time::Duration;

use text_editor_interface::http::Response;
use text_editor_interface::text::{cut, length, plain, plain_name, short, wrap};
use text_editor_interface::{Line, Piece, Tone};

use crate::json;
use crate::masks::Masks;

/// Maximum number of lines of a body in the block. The rest is in the pane.
const MOST_LINES: usize = 20;
/// Maximum number of lines of a body in the pane.
const MOST_ROWS: usize = 20_000;
/// Number of cells between two parts of a line.
const GAP: usize = 2;
/// The spaces in place of a tab.
const TAB: &str = "    ";
/// The minimum width of the pane in cells, for the line breaks.
const NARROWEST: usize = 20;

/// The end of a request.
#[derive(Clone, Debug)]
pub struct Arrived {
    /// The number of the run, which is higher for a later one.
    pub number: u64,
    /// The method and the address, without the secrets.
    pub title: String,
    pub time: Duration,
    /// Remarks about the request for the user.
    pub notes: Vec<&'static str>,
    pub end: End,
}

#[derive(Clone, Debug)]
pub enum End {
    Response(Shown),
    /// The reason why no response has arrived.
    Failed(String),
    /// The user has stopped the request.
    Stopped,
    /// The response was removed, because all responses together were too large.
    Removed,
}

/// A response with its visible text, which does not contain the secrets of the request.
#[derive(Clone, Debug)]
pub struct Shown {
    pub response: Rc<Response>,
    status: String,
    headers: Vec<(String, String)>,
    /// The body, or `None` if it is not text.
    text: Option<String>,
}

impl Shown {
    pub fn new(response: Response, masks: &Masks) -> Self {
        let hide = |text: &str| plain_name(&masks.hide(text));
        let reason =
            if response.reason.is_empty() { known_reason(response.code) } else { &response.reason };
        let status = format!("{} {}", response.code, hide(reason)).trim_end().to_owned();
        let headers = response.headers.iter().map(|(name, value)| (hide(name), hide(value)));
        let headers = headers.collect();
        let text = as_text(&response).map(|text| {
            let text = masks.hide(&text);
            plain(&json::indent(&text).unwrap_or(text).replace('\t', TAB))
        });
        Self { response: Rc::new(response), status, headers, text }
    }

    fn weight(&self) -> usize {
        self.response.body.len() + self.text.as_ref().map_or(0, String::len)
    }

    fn header(&self, name: &str) -> Option<&str> {
        let own = self.headers.iter().find(|(own, _)| own.eq_ignore_ascii_case(name));
        own.map(|(_, value)| value.as_str())
    }

    /// Returns the type of the body, such as `application/json`.
    fn kind(&self) -> &str {
        let kind = self.header("content-type").unwrap_or_default();
        kind.split(';').next().unwrap_or_default().trim()
    }

    /// Returns the lines of the body without the empty ones at its end, or a remark about it.
    fn body(&self) -> Result<impl Iterator<Item = &str>, String> {
        let encoding = self.header("content-encoding").filter(|own| *own != "identity");
        match (&self.text, encoding) {
            (Some(text), _) => Ok(text.trim_end().lines()),
            (None, Some(encoding)) => {
                Err(format!("The body is compressed with {encoding}, because of Accept-Encoding"))
            }
            (None, None) => Err("The body is not text".into()),
        }
    }
}

/// Returns the text of a body, or `None` for other data.
fn as_text(response: &Response) -> Option<Cow<'_, str>> {
    let body = &response.body;
    if body.contains(&0) {
        return None;
    }
    if let Ok(text) = std::str::from_utf8(body) {
        return Some(text.into());
    }
    let kind = response.header("content-type").unwrap_or_default().to_ascii_lowercase();
    let charset = kind.split_once("charset=").map_or("", |(_, charset)| charset);
    let charset = charset.trim_matches('"').split([';', ' ']).next().unwrap_or_default();
    if matches!(charset, "iso-8859-1" | "latin1" | "windows-1252") {
        return Some(body.iter().map(|&byte| char::from(byte)).collect());
    }
    kind.starts_with("text/").then(|| String::from_utf8_lossy(body))
}

/// Returns the usual text for a code, because HTTP/2 servers behind a proxy leave it out.
const fn known_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

impl Arrived {
    /// Returns the number of bytes in the memory.
    pub fn weight(&self) -> usize {
        if let End::Response(shown) = &self.end { shown.weight() } else { 0 }
    }

    /// Returns the lines for the block below the request.
    pub fn block(&self, width: usize) -> Vec<Line> {
        let mut lines = self.head(false);
        let End::Response(shown) = &self.end else { return lines };
        match shown.body() {
            Ok(body) => {
                let mut body = body.peekable();
                let mut is_cut = false;
                for text in body.by_ref().take(MOST_LINES) {
                    is_cut |= length(text) > width;
                    lines.push(line(&cut(text, width), Tone::Plain));
                }
                let more = body.count();
                let note = match more {
                    0 if !is_cut => return lines,
                    0 => "C-c C-o opens the whole response".to_owned(),
                    1 => "1 more line, C-c C-o opens the whole response".to_owned(),
                    more => format!("{more} more lines, C-c C-o opens the whole response"),
                };
                lines.push(line(&note, Tone::Quiet));
            }
            Err(note) => lines.push(line(&note, Tone::Quiet)),
        }
        lines
    }

    /// Returns the lines for the pane, with the address and all headers.
    pub fn page(&self, width: usize, is_old: bool) -> Vec<Line> {
        let width = width.max(NARROWEST);
        let wrapped = |text: &str| wrap(text, width).into_iter();
        let mut lines: Vec<_> = wrapped(&self.title).map(|own| line(&own, Tone::Head)).collect();
        lines.extend(self.head(is_old));
        let End::Response(shown) = &self.end else { return lines };
        for (name, value) in &shown.headers {
            let mut texts = wrapped(&format!("{name}: {value}"));
            let first = texts.next().unwrap_or_default();
            let (name, value) = first.split_at(first.find(':').map_or(0, |end| end + 1));
            let start = length(name) + value.len() - value.trim_start().len();
            let value = Piece::new(start, value.trim_start(), Tone::Plain);
            let pieces = vec![Piece::new(0, name, Tone::Quiet), value];
            lines.push(Line { pieces, ..Line::default() });
            lines.extend(texts.map(|text| line(&text, Tone::Plain)));
        }
        lines.push(Line::default());
        match shown.body() {
            Ok(mut body) => {
                let mut rows = body.by_ref().flat_map(wrapped);
                lines.extend(rows.by_ref().take(MOST_ROWS).map(|text| line(&text, Tone::Plain)));
                if rows.next().is_some() {
                    let note = format!("Only the first {MOST_ROWS} lines of the body are here");
                    lines.push(line(&note, Tone::Quiet));
                }
            }
            Err(note) => lines.push(line(&note, Tone::Quiet)),
        }
        lines
    }

    /// Returns the line with the status, the time and the size, and the remarks after it.
    fn head(&self, is_old: bool) -> Vec<Line> {
        let time = Some(time(self.time));
        let (status, tone, rest) = match &self.end {
            End::Response(shown) => {
                let tone = if shown.response.code < 400 { Tone::Head } else { Tone::Wrong };
                let kind = Some(shown.kind().to_owned()).filter(|kind| !kind.is_empty());
                let size = Some(size(shown.response.body.len()));
                (shown.status.as_str(), tone, [time, size, kind])
            }
            End::Failed(reason) => (reason.as_str(), Tone::Wrong, [time, None, None]),
            End::Stopped => ("Stopped", Tone::Quiet, [time, None, None]),
            End::Removed => {
                let note = "This response was removed, because all responses were too large";
                (note, Tone::Quiet, [None, None, None])
            }
        };
        let mut first = line(status, tone);
        let mut start = length(status);
        for text in rest.into_iter().flatten().chain(is_old.then(|| "outdated".to_owned())) {
            start += GAP;
            first.pieces.push(Piece::new(start, text.clone(), Tone::Quiet));
            start += length(&text);
        }
        let mut lines = vec![first];
        if let End::Response(shown) = &self.end
            && (300..400).contains(&shown.response.code)
            && let Some(address) = shown.header("location")
        {
            lines.push(line(&format!("Location: {address}"), Tone::Plain));
        }
        lines.extend(self.notes.iter().map(|note| line(note, Tone::Quiet)));
        lines
    }
}

/// Returns a line with one look.
pub fn line(text: &str, tone: Tone) -> Line {
    let piece = Some(Piece::new(0, text, tone)).filter(|piece| !piece.text.is_empty());
    Line { pieces: piece.into_iter().collect(), ..Line::default() }
}

/// Formats a time, such as `132 ms`, `1.4 s` or `2 min 5 s`.
fn time(time: Duration) -> String {
    let milliseconds = time.as_millis();
    let tenths = (milliseconds + 50) / 100;
    if milliseconds < 1000 {
        format!("{milliseconds} ms")
    } else if tenths < 600 {
        format!("{}.{} s", tenths / 10, tenths % 10)
    } else {
        format!("{} min {} s", time.as_secs() / 60, time.as_secs() % 60)
    }
}

fn size(count: usize) -> String {
    let bytes = if count == 1 { "byte" } else { "bytes" };
    format!("{} {bytes}", short(count.try_into().unwrap_or(u64::MAX)))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn arrived(code: u16, headers: &[(&str, &str)], body: &[u8]) -> Arrived {
        let mut masks = Masks::default();
        masks.add("s3cret");
        let own = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
        let headers = headers.iter().map(own).collect();
        let response = Response { code, headers, body: body.into(), ..Response::default() };
        Arrived {
            number: 1,
            title: "GET http://a/".into(),
            time: Duration::from_millis(132),
            notes: Vec::new(),
            end: End::Response(Shown::new(response, &masks)),
        }
    }

    fn text(line: &Line) -> String {
        line.pieces.iter().fold(String::new(), |mut text, piece| {
            text.push_str(&" ".repeat(usize::from(piece.cell) - length(&text)));
            text + &piece.text
        })
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(text).collect()
    }

    #[test]
    fn a_block_starts_with_the_status_and_shows_json_on_several_lines() {
        let json = [("Content-Type", "application/json; charset=utf-8")];
        let own = arrived(200, &json, br#"{"a":"s3cret"}"#);
        let lines = own.block(80);
        let first = "200 OK  132 ms  14 bytes  application/json";
        assert_eq!(texts(&lines), [first, "{", "  \"a\": \"***\"", "}"]);
        assert_eq!(lines[0].pieces[0].tone, Tone::Head);
        assert_eq!(lines[0].pieces[1].tone, Tone::Quiet);
        let wrong = arrived(503, &[], b"").block(80);
        assert_eq!(texts(&wrong), ["503 Service Unavailable  132 ms  0 bytes"]);
        assert_eq!(wrong[0].pieces[0].tone, Tone::Wrong);
    }

    #[test]
    fn a_long_body_is_cut_in_the_block() {
        let lines = |count: usize| "line\n".repeat(count);
        let block = |body: &str| texts(&arrived(200, &[], body.as_bytes()).block(10));
        assert_eq!(block(&lines(20)).len(), 21);
        let long = block(&lines(22));
        assert_eq!(long.len(), 22);
        assert_eq!(long[21], "2 more lines, C-c C-o opens the whole response");
        assert_eq!(block(&lines(21))[21], "1 more line, C-c C-o opens the whole response");
        let wide = block("0123456789\n0123456789a");
        let last = "C-c C-o opens the whole response";
        assert_eq!(wide[1..], ["0123456789", "012345678\u{2026}", last]);
    }

    #[test]
    fn the_pane_has_all_headers_and_all_lines() {
        let headers = [("X-Long", "one two three four five"), ("Set-Cookie", "a=s3cret")];
        let own = arrived(302, &headers, b"0123456789012345678901234\n\tb\r\n\n");
        let page = own.page(20, true);
        let expected = [
            "GET http://a/",
            "302 Found  132 ms  31 bytes  outdated",
            "X-Long: one two",
            "three four five",
            "Set-Cookie: a=***",
            "",
            "01234567890123456789",
            "01234",
            "    b",
        ];
        assert_eq!(texts(&page), expected);
        assert_eq!(
            page[2].pieces.iter().map(|own| own.tone).collect::<Vec<_>>(),
            [Tone::Quiet, Tone::Plain]
        );
        let many = arrived(200, &[], "a\n".repeat(MOST_ROWS + 1).as_bytes()).page(80, false);
        assert_eq!(texts(&many).last().unwrap(), "Only the first 20000 lines of the body are here");
    }

    #[test]
    fn a_redirect_shows_where_it_leads() {
        let own = arrived(301, &[("location", "https://a/?key=s3cret")], b"").block(80);
        assert_eq!(texts(&own)[1], "Location: https://a/?key=***");
        assert_eq!(arrived(200, &[("location", "/a")], b"").block(80).len(), 1);
    }

    #[test]
    fn a_body_that_is_not_text_is_only_named() {
        let block = |headers: &[(&str, &str)], body: &[u8]| {
            texts(&arrived(200, headers, body).block(80))[1].clone()
        };
        assert_eq!(block(&[("content-type", "image/png")], b"\x89PNG\0"), "The body is not text");
        assert_eq!(block(&[], b"\xff\xfe"), "The body is not text");
        let gzip = [("content-encoding", "gzip"), ("content-type", "text/html")];
        let note = "The body is compressed with gzip, because of Accept-Encoding";
        assert_eq!(block(&gzip, b"\x1f\x8b\0"), note);
        let latin = [("content-type", "text/plain; charset=ISO-8859-1")];
        assert_eq!(block(&latin, b"\xe9"), "\u{e9}");
        assert_eq!(block(&[("content-type", "text/plain")], b"a\xff"), "a\u{fffd}");
        // The text of a server cannot move the rest of the line.
        assert_eq!(block(&[], "a\u{202e}b\u{1b}[2J".as_bytes()), "ab\u{fffd}[2J");
    }

    #[test]
    fn the_other_ends_have_a_reason() {
        let own = |end| Arrived { end, ..arrived(200, &[], b"") };
        let lines = |end| texts(&own(end).block(80));
        assert_eq!(lines(End::Failed("No server".into())), ["No server  132 ms"]);
        assert_eq!(lines(End::Stopped), ["Stopped  132 ms"]);
        assert_eq!(own(End::Removed).block(80).len(), 1);
    }

    #[test]
    fn a_time_and_a_size_are_short() {
        for (milliseconds, expected) in [
            (0, "0 ms"),
            (999, "999 ms"),
            (1000, "1.0 s"),
            (59_940, "59.9 s"),
            (125_900, "2 min 5 s"),
        ] {
            assert_eq!(time(Duration::from_millis(milliseconds)), expected);
        }
        assert_eq!([1, 1023, 1500].map(size), ["1 byte", "1023 bytes", "1.5k bytes"]);
    }

    proptest! {
        #[test]
        fn a_damaged_response_has_lines_that_fit(
            code in any::<u16>(),
            kind in "(text/|application/json|image/png)?(; ?charset=\"?latin1)?[ -~é]{0,8}",
            body in prop_oneof![
                prop::collection::vec(any::<u8>(), 0..200),
                "[\\[{\"a:1,}\\]\\\\ \n\t界]{0,60}".prop_map(String::into_bytes),
            ],
            width in 0_usize..60,
        ) {
            let own = arrived(code, &[("Content-Type", &kind), ("Location", &kind)], &body);
            let block = own.block(width);
            prop_assert!(block.len() <= MOST_LINES + 3);
            let end = |line: &Line| length(&text(line));
            prop_assert!(own.page(width, false).iter().skip(2).all(|line| end(line) <= 80));
        }
    }
}
