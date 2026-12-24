#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

use std::io::ErrorKind;

use text_editor_protocol::{Call, FileId, LONGEST_FRAME, Request, VERSION, read, write};
use text_editor_text::{Change, Edit};

fn request() -> Request {
    let change = Change::new(vec![Edit::new(1..2, "é\n")]).unwrap();
    Request { id: 7, call: Call::Edit { file: FileId(3), change } }
}

#[test]
fn messages_come_back_in_order() {
    let hello = Request { id: 1, call: Call::Hello { version: VERSION } };
    let mut bytes = Vec::new();
    write(&mut bytes, &hello).unwrap();
    write(&mut bytes, &request()).unwrap();
    let mut reader = bytes.as_slice();
    assert_eq!(read(&mut reader).unwrap(), Some(hello));
    assert_eq!(read(&mut reader).unwrap(), Some(request()));
    assert_eq!(read::<Request>(&mut reader).unwrap(), None);
}

#[test]
fn a_connection_that_ends_inside_a_message_is_an_error() {
    let mut bytes = Vec::new();
    write(&mut bytes, &request()).unwrap();
    for length in 1..bytes.len() {
        let error = read::<Request>(&mut &bytes[..length]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnexpectedEof, "after {length} bytes");
    }
}

#[test]
fn a_length_that_is_too_large_is_refused_before_reading() {
    let bytes = (LONGEST_FRAME + 1).to_le_bytes();
    let error = read::<Request>(&mut bytes.as_slice()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
}

#[test]
fn a_damaged_message_is_an_error() {
    let mut bytes = 3_u32.to_le_bytes().to_vec();
    bytes.extend([1, 250, 250]);
    let error = read::<Request>(&mut bytes.as_slice()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
}
