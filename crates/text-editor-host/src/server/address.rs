//! The addresses of files as language servers write them.

use std::path::{Path, PathBuf};

pub fn uri(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    let mut uri = String::from("file://");
    if !path.starts_with('/') {
        uri.push('/');
    }
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~:".contains(&byte) {
            uri.push(byte.into());
        } else {
            uri.push('%');
            uri.extend(
                [byte >> 4, byte & 15]
                    .map(|digit| char::from(b"0123456789ABCDEF"[usize::from(digit)])),
            );
        }
    }
    uri
}

/// The file with an address, unless the address means something else.
pub fn file(uri: &str) -> Option<PathBuf> {
    let path = decode(uri.strip_prefix("file://")?)?;
    Some(if cfg!(windows) { windows(&path).into() } else { path.into() })
}

fn decode(text: &str) -> Option<String> {
    let mut rest = text.bytes();
    let mut bytes = Vec::new();
    while let Some(byte) = rest.next() {
        bytes.push(if byte == b'%' {
            let digit = |byte: u8| char::from(byte).to_digit(16);
            let value = digit(rest.next()?)? * 16 + digit(rest.next()?)?;
            u8::try_from(value).ok()?
        } else {
            byte
        });
    }
    String::from_utf8(bytes).ok()
}

/// The path that Windows knows for the path of an address, such as `/c:/work`.
fn windows(path: &str) -> String {
    let has_drive =
        matches!(path.as_bytes(), [b'/', drive, b':', ..] if drive.is_ascii_alphabetic());
    let path = if has_drive { &path[1..] } else { path };
    path.replace('/', "\\")
}

/// Whether two paths mean one file. Servers on Windows write the drive in small letters.
pub fn same(one: &Path, other: &Path) -> bool {
    if cfg!(windows) { one.as_os_str().eq_ignore_ascii_case(other) } else { one == other }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_leads_back_to_its_file() {
        let path = "/work/a b%/é#.rs";
        assert_eq!(uri(Path::new(path)), "file:///work/a%20b%25/%C3%A9%23.rs");
        assert_eq!(decode("/work/a%20b%25/%c3%A9%23.rs").as_deref(), Some(path));
    }

    #[test]
    fn a_drive_can_have_small_letters_and_a_hidden_colon() {
        assert_eq!(uri(Path::new(r"C:\work\a.rs")), "file:///C:/work/a.rs");
        let path = decode("/c%3A/work/a%20b.rs").unwrap();
        assert_eq!(windows(&path), r"c:\work\a b.rs");
        assert_eq!(windows("/work/c:"), r"\work\c:");
    }

    #[test]
    fn an_address_that_names_no_file_is_refused() {
        for uri in ["untitled:a", "https://a/b.rs", "file:///a%2", "file:///a%+1", "file:///%FF"] {
            assert_eq!(file(uri), None, "{uri}");
        }
    }
}
