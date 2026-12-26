use std::ops::Range;

use super::{Encoding, Fault, Result};

/// A value of a row.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

/// Returns the number with a variable length at a position, and the position after it.
pub fn varint(data: &[u8], at: usize) -> Result<(i64, usize)> {
    let mut value: u64 = 0;
    for index in 0..9 {
        let place = at.saturating_add(index);
        let byte = *data.get(place).ok_or(Fault::Damaged("a number does not end"))?;
        if index == 8 {
            return Ok(((value << 8 | u64::from(byte)).cast_signed(), place + 1));
        }
        value = value << 7 | u64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Ok((value.cast_signed(), place + 1));
        }
    }
    Err(Fault::Damaged("a number does not end"))
}

/// The content of a row. Its header has the type of each value.
pub struct Record<'a> {
    content: &'a [u8],
    encoding: Encoding,
    /// The type and the place of each value.
    values: Vec<(i64, Range<usize>)>,
}

impl<'a> Record<'a> {
    pub fn read(content: &'a [u8], encoding: Encoding) -> Result<Self> {
        let (size, mut at) = varint(content, 0)?;
        let end = usize::try_from(size).ok().filter(|end| *end <= content.len());
        let end = end.ok_or(Fault::Damaged("the header of a row is too long"))?;
        let (mut values, mut start) = (Vec::new(), end);
        while at < end {
            let (kind, next) = varint(content, at)?;
            let length = match kind {
                0 | 8 | 9 => 0,
                1..=4 => usize::try_from(kind).unwrap_or(0),
                5 => 6,
                6 | 7 => 8,
                12.. => usize::try_from((kind - 12) / 2).unwrap_or(usize::MAX),
                _ => return Err(Fault::Damaged("a value has an unknown type")),
            };
            let after = start.checked_add(length).filter(|end| *end <= content.len());
            let after = after.ok_or(Fault::Damaged("a value is not in its row"))?;
            values.push((kind, start..after));
            (at, start) = (next, after);
        }
        Ok(Self { content, encoding, values })
    }

    /// Returns a value. A row from before a new column of the table does not have its value.
    pub fn value(&self, index: usize) -> Result<Value> {
        let Some((kind, place)) = self.values.get(index) else { return Ok(Value::Null) };
        let bytes = &self.content[place.clone()];
        Ok(match kind {
            0 => Value::Null,
            1..=6 => Value::Integer(integer(bytes)),
            7 => {
                let bits = bytes.try_into().map_err(|_| Fault::Damaged("a value is too short"))?;
                Value::Real(f64::from_be_bytes(bits))
            }
            8 | 9 => Value::Integer(kind - 8),
            kind if kind % 2 == 0 => Value::Blob(bytes.to_vec()),
            _ => Value::Text(text(bytes, self.encoding)),
        })
    }
}

/// Returns a number with 1 to 8 bytes and a sign.
fn integer(bytes: &[u8]) -> i64 {
    let sign = if bytes.first().is_some_and(|first| first & 0x80 != 0) { -1 } else { 0 };
    bytes.iter().fold(sign, |value, byte| value << 8 | i64::from(*byte))
}

fn text(bytes: &[u8], encoding: Encoding) -> String {
    let read = match encoding {
        Encoding::Utf8 => return String::from_utf8_lossy(bytes).into_owned(),
        Encoding::Utf16Le => u16::from_le_bytes,
        Encoding::Utf16Be => u16::from_be_bytes,
    };
    let units = bytes.as_chunks().0.iter().map(|unit| read(*unit));
    char::decode_utf16(units).map(|one| one.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_has_one_to_nine_bytes() {
        for (bytes, value) in [
            (&[0x00][..], 0),
            (&[0x7f], 127),
            (&[0x81, 0x00], 128),
            (&[0x82, 0x80, 0x01], 32769),
            (&[0xff; 9], -1),
        ] {
            assert_eq!(varint(bytes, 0), Ok((value, bytes.len())));
            varint(&bytes[..bytes.len() - 1], 0).unwrap_err();
        }
        varint(&[0], usize::MAX).unwrap_err();
    }

    #[test]
    fn each_type_of_a_value_is_read() {
        // The header has 9 bytes, and the types are: nothing, -2, 256, 1, 2.5, `é`, `ab`.
        let mut row = vec![8, 0, 1, 2, 9, 7, 17, 16, 0xfe, 1, 0];
        row.extend(2.5_f64.to_be_bytes());
        row.extend("\u{e9}ab".bytes());
        let record = Record::read(&row, Encoding::Utf8).unwrap();
        let values = [
            Value::Null,
            Value::Integer(-2),
            Value::Integer(256),
            Value::Integer(1),
            Value::Real(2.5),
            Value::Text("\u{e9}".into()),
            Value::Blob(b"ab".to_vec()),
            Value::Null,
        ];
        for (index, value) in values.iter().enumerate() {
            assert_eq!(record.value(index).as_ref(), Ok(value));
        }
        assert!(Record::read(&row[..row.len() - 1], Encoding::Utf8).is_err());
        assert!(Record::read(&[2, 10], Encoding::Utf8).is_err());
    }

    #[test]
    fn a_text_can_have_two_bytes_for_each_unit() {
        assert_eq!(text(&[0xe9, 0, b'a', 0], Encoding::Utf16Le), "\u{e9}a");
        assert_eq!(text(&[0xd8, 0x3d, 0xde, 0, 0, b'a', 7], Encoding::Utf16Be), "\u{1f600}a");
        assert_eq!(text(&[0xd8, 0x3d], Encoding::Utf16Be), "\u{fffd}");
    }
}
