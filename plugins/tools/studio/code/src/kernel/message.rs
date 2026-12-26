use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use uuid::Uuid;

/// The delimiter between the addresses of a message and its parts.
const DELIMITER: &[u8] = b"<IDS|MSG>";
const VERSION: &str = "5.3";

/// A message of a kernel.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub kind: String,
    pub id: String,
    /// The request that this message belongs to.
    pub parent: Option<String>,
    pub metadata: Value,
    pub content: Value,
}

/// Writes and reads messages, which are signed with the key of a kernel.
#[derive(Clone, Debug)]
pub struct Signer {
    key: String,
    session: String,
}

impl Signer {
    pub fn new(key: &str) -> Self {
        Self { key: key.to_owned(), session: Uuid::new_v4().to_string() }
    }

    /// Creates a request, and returns its ID and its parts.
    pub fn request(&self, kind: &str, content: &Value) -> (String, Vec<Vec<u8>>) {
        let id = Uuid::new_v4().to_string();
        let header = json!({
            "msg_id": id,
            "msg_type": kind,
            "session": self.session,
            "username": "text-editor",
            "date": date(SystemTime::now()),
            "version": VERSION,
        });
        let parts = [&header, &json!({}), &json!({}), content].map(ToString::to_string);
        let signature = self.sign(&parts).finalize().into_bytes();
        let signature: Vec<String> = signature.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut frames = vec![DELIMITER.to_vec(), signature.concat().into_bytes()];
        frames.extend(parts.map(String::into_bytes));
        (id, frames)
    }

    pub fn read(&self, frames: &[impl AsRef<[u8]>]) -> Result<Message, String> {
        let start = frames.iter().position(|frame| frame.as_ref() == DELIMITER);
        let start = start.ok_or("The delimiter is missing")?;
        let [signature, parts @ ..] = &frames[start + 1..] else {
            return Err("The signature is missing".into());
        };
        let parts = parts.get(..4).ok_or("The message is incomplete")?;
        let signature = bytes(signature.as_ref()).ok_or("The signature is not hexadecimal")?;
        self.sign(parts).verify_slice(&signature).map_err(|_| "The signature does not match")?;
        // Python writes a character such as `\udcff` as one byte, which JSON does not allow.
        let read = |part: usize| {
            let text = String::from_utf8_lossy(parts[part].as_ref());
            serde_json::from_str::<Value>(&text).map_err(|error| error.to_string())
        };
        let (header, parent) = (read(0)?, read(1)?);
        let word = |value: &Value, name| value[name].as_str().map(str::to_owned);
        Ok(Message {
            kind: word(&header, "msg_type").ok_or("The type of the message is missing")?,
            id: word(&header, "msg_id").unwrap_or_default(),
            parent: word(&parent, "msg_id"),
            metadata: read(2)?,
            content: read(3)?,
        })
    }

    fn sign(&self, parts: &[impl AsRef<[u8]>]) -> Hmac<Sha256> {
        let key = self.key.as_bytes();
        // HMAC accepts a key of any length.
        let mut signature = Hmac::<Sha256>::new_from_slice(key).unwrap_or_else(|_| unreachable!());
        for part in parts {
            signature.update(part.as_ref());
        }
        signature
    }
}

/// Parses hexadecimal digits.
fn bytes(text: &[u8]) -> Option<Vec<u8>> {
    let digit = |letter: u8| char::from(letter).to_digit(16);
    let byte = |pair: &[u8]| {
        let [high, low] = pair else { return None };
        u8::try_from(digit(*high)? * 16 + digit(*low)?).ok()
    };
    text.chunks(2).map(byte).collect()
}

/// Formats a time as in `2026-12-25T10:00:00.000Z`.
fn date(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let (seconds, thousandths) = (since.as_secs(), since.subsec_millis());
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    let (year, month, day) = day(days);
    let (hour, minute, second) = (rest / 3600, rest / 60 % 60, rest % 60);
    format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{thousandths:03}Z")
}

/// Returns the year, the month and the day after a number of days since the start of 1970.
const fn day(days: u64) -> (u64, u64, u64) {
    // The count starts in March of the year 0, so that a leap day is the last day of a year. The
    // calendar repeats every 400 years, which are 146,097 days.
    let days = days + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 { (month + 3, 0) } else { (month - 9, 1) };
    (era * 400 + year + next, month, day)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_time_is_written_as_a_date() {
        let at = |thousandths| date(UNIX_EPOCH + Duration::from_millis(thousandths));
        assert_eq!(at(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(at(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(at(1_798_239_599_042), "2026-12-25T22:59:59.042Z");
        assert_eq!(at(4_107_542_400_000), "2100-03-01T00:00:00.000Z");
    }
}
