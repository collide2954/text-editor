//! Conversion between file paths and the `file` URIs of LSP.

use std::path::{Path, PathBuf};

pub fn uri(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    // On Windows, a network path starts with `//server/share` or `//?/UNC/server/share`.
    let network = path.strip_prefix("//?/UNC/");
    let network = network.or_else(|| path.strip_prefix("//").filter(|path| !path.starts_with('?')));
    let path = network.or_else(|| path.strip_prefix("//?/")).unwrap_or(&path);
    let mut uri = String::from("file://");
    if network.is_none() && !path.starts_with('/') {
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

/// Returns the path of a `file` URI, or `None` if the URI is not a valid path on this system.
pub fn file(uri: &str) -> Option<PathBuf> {
    let address = uri.strip_prefix("file://")?;
    let here = address.strip_prefix("localhost").filter(|path| path.starts_with('/'));
    let path = decode(here.unwrap_or(address))?;
    if cfg!(windows) {
        return Some(windows(&path).into());
    }
    path.starts_with('/').then(|| path.into())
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

/// Converts the decoded path of a URI, such as `/c:/work` or `server/share`, to a Windows path.
fn windows(path: &str) -> String {
    let has_drive =
        matches!(path.as_bytes(), [b'/', drive, b':', ..] if drive.is_ascii_alphabetic());
    let network = if path.starts_with('/') { "" } else { "//" };
    let path = if has_drive { &path[1..] } else { path };
    format!("{network}{path}").replace('/', "\\")
}

/// Whether two paths name the same file. On Windows, this ignores case, because servers write the
/// drive letter in lowercase.
pub fn same(one: &Path, other: &Path) -> bool {
    if cfg!(windows) { uri(one).eq_ignore_ascii_case(&uri(other)) } else { one == other }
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
    fn a_file_on_the_network_has_a_computer_in_its_address() {
        let address = "file://server/share/a%20b.rs";
        assert_eq!(uri(Path::new(r"\\?\UNC\server\share\a b.rs")), address);
        assert_eq!(uri(Path::new(r"\\server\share\a b.rs")), address);
        assert_eq!(windows("server/share/a b.rs"), r"\\server\share\a b.rs");
        assert_eq!(file("file://localhost/work/a.rs"), file("file:///work/a.rs"));
        if !cfg!(windows) {
            assert_eq!(file(address), None);
        }
    }

    #[test]
    fn an_address_that_names_no_file_is_refused() {
        for uri in ["untitled:a", "https://a/b.rs", "file:///a%2", "file:///a%+1", "file:///%FF"] {
            assert_eq!(file(uri), None, "{uri}");
        }
    }
}
