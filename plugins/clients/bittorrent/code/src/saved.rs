//! The state of the client that stays until the next start.

use std::collections::BTreeSet;

use frostwire_dht::bencode::{Entry, Node, NodeKind, decode_with_limits};
use text_editor_interface::text::plain_name;

use crate::hash::InfoHash;
use crate::shared::Settings;

/// The limits for a saved value.
const DEPTH: usize = 6;
const VALUES: i64 = 200_000;

/// The choices of the user for all torrents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choices {
    /// The highest speeds in bytes for each second.
    pub down: Option<u64>,
    pub up: Option<u64>,
    /// The part of a torrent in percent that the client uploads before it stops.
    pub ratio: Option<u32>,
    /// Whether the user knows that others see the address of this computer.
    pub has_agreed: bool,
}

impl Default for Choices {
    fn default() -> Self {
        // An upload without a limit makes the connection slow for everything else.
        Self { down: None, up: Some(500 * 1024), ratio: Some(200), has_agreed: false }
    }
}

impl Choices {
    /// The name of the saved value.
    pub const NAME: &'static str = "settings";

    /// Changes the settings of a client to these choices.
    pub fn apply(self, settings: Settings) -> Settings {
        Settings { down: self.down, up: self.up, ratio: self.ratio, ..settings }
    }

    pub fn write(self) -> Vec<u8> {
        let mut saved = Entry::dict();
        let ratio = self.ratio.map(u64::from);
        for (key, value) in [("down", self.down), ("up", self.up), ("ratio", ratio)] {
            if let Some(value) = value {
                saved.set(key, number(value));
            }
        }
        saved.set("agreed", self.has_agreed);
        saved.encode()
    }

    pub fn read(bytes: &[u8]) -> Option<Self> {
        let saved = decode(bytes)?;
        let value = |key: &str| {
            let value = saved.dict_find_int(key.as_bytes())?.int_value();
            u64::try_from(value).ok()
        };
        let speed = |key: &str| value(key).filter(|speed| *speed > 0);
        let ratio = value("ratio").and_then(|ratio| ratio.try_into().ok());
        let has_agreed = value("agreed") == Some(1);
        Some(Self { down: speed("down"), up: speed("up"), ratio, has_agreed })
    }
}

/// The progress of a torrent.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "each one is a fact of its own")]
pub struct Saved {
    pub hash: InfoHash,
    pub name: Option<String>,
    /// The name of the file or the folder on the disk.
    pub place: Option<String>,
    pub trackers: Vec<Vec<String>>,
    pub have: Vec<u8>,
    pub partial: Vec<u8>,
    pub skipped: BTreeSet<usize>,
    pub uploaded: u64,
    pub downloaded: u64,
    pub is_paused: bool,
    pub is_complete: bool,
    pub needs_check: bool,
    pub ignores_ratio: bool,
    pub waits: bool,
}

fn number(value: u64) -> Entry {
    Entry::Int(value.try_into().unwrap_or(i64::MAX))
}

fn text(node: &Node<'_>) -> String {
    String::from_utf8_lossy(node.string_value()).into_owned()
}

/// Reads a dictionary that the client has written.
pub fn decode(bytes: &[u8]) -> Option<Node<'_>> {
    let node = decode_with_limits(bytes, DEPTH, VALUES).ok()?;
    Some(node).filter(|node| node.kind() == NodeKind::Dict)
}

impl Saved {
    pub fn write(&self) -> Vec<u8> {
        let mut saved = Entry::dict();
        saved.set("hash", self.hash.0.to_vec());
        if let Some(name) = &self.name {
            saved.set("name", name.as_str());
        }
        if let Some(place) = &self.place {
            saved.set("place", place.as_str());
        }
        let group = |group: &Vec<String>| {
            Entry::List(group.iter().map(|url| Entry::from(url.as_str())).collect())
        };
        saved.set("trackers", Entry::List(self.trackers.iter().map(group).collect()));
        saved.set("have", self.have.clone());
        saved.set("partial", self.partial.clone());
        let skipped = self.skipped.iter().map(|file| number(*file as u64));
        saved.set("skipped", Entry::List(skipped.collect()));
        saved.set("uploaded", number(self.uploaded));
        saved.set("downloaded", number(self.downloaded));
        saved.set("paused", self.is_paused);
        saved.set("complete", self.is_complete);
        saved.set("check", self.needs_check);
        saved.set("ignores ratio", self.ignores_ratio);
        saved.set("waits", self.waits);
        saved.encode()
    }

    pub fn read(bytes: &[u8]) -> Option<Self> {
        let saved = decode(bytes)?;
        let hash = saved.dict_find_string_value(b"hash", b"").try_into().ok()?;
        let list =
            |key: &str| saved.dict_find_list(key.as_bytes()).into_iter().flat_map(Node::list_iter);
        let count =
            |key: &str| saved.dict_find_int_value(key.as_bytes(), 0).try_into().unwrap_or(0);
        let is_set = |key: &str| saved.dict_find_int_value(key.as_bytes(), 0) != 0;
        let trackers = list("trackers").map(|group| group.list_iter().map(text).collect());
        let skipped = list("skipped").filter_map(|file| file.int_value().try_into().ok());
        Some(Self {
            hash: InfoHash(hash),
            name: saved.dict_find_string(b"name").map(|name| plain_name(&text(name))),
            place: saved.dict_find_string(b"place").map(text),
            trackers: trackers.collect(),
            have: saved.dict_find_string_value(b"have", b"").to_vec(),
            partial: saved.dict_find_string_value(b"partial", b"").to_vec(),
            skipped: skipped.collect(),
            uploaded: count("uploaded"),
            downloaded: count("downloaded"),
            is_paused: is_set("paused"),
            is_complete: is_set("complete"),
            needs_check: is_set("check"),
            ignores_ratio: is_set("ignores ratio"),
            waits: is_set("waits"),
        })
    }
}

/// Writes the list of the torrents in their order.
pub fn write_list(hashes: impl Iterator<Item = InfoHash>) -> Vec<u8> {
    let mut list = Entry::dict();
    list.set("torrents", hashes.map(|hash| hash.0).collect::<Vec<_>>().concat());
    list.encode()
}

pub fn read_list(bytes: &[u8]) -> Vec<InfoHash> {
    let list = decode(bytes);
    let hashes = list.as_ref().map(|list| list.dict_find_string_value(b"torrents", b""));
    hashes.unwrap_or_default().as_chunks().0.iter().map(|hash| InfoHash(*hash)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_torrent_comes_back() {
        let saved = Saved {
            hash: InfoHash([7; 20]),
            name: Some("Plan \u{e9}".into()),
            place: Some("Plan (2)".into()),
            trackers: vec![vec!["http://a.example".into(), "udp://b.example:1".into()], vec![]],
            have: vec![0xff, 0],
            partial: vec![0x01, 0],
            skipped: [1, 40].into(),
            uploaded: u64::from(u32::MAX) * 4,
            downloaded: 5,
            is_paused: true,
            is_complete: false,
            needs_check: true,
            ignores_ratio: false,
            waits: true,
        };
        assert_eq!(Saved::read(&saved.write()), Some(saved));
        assert_eq!(Saved::read(b"d4:hash3:abce"), None);
        assert_eq!(Saved::read(b"i5e"), None);
    }

    #[test]
    fn the_choices_come_back() {
        let choices = Choices { down: Some(1), up: None, ratio: None, has_agreed: true };
        assert_eq!(Choices::read(&choices.write()), Some(choices));
        assert_eq!(Choices::read(&Choices::default().write()), Some(Choices::default()));
        assert_eq!(Choices::read(b"d2:upi-5ee").unwrap().up, None);
        assert_eq!(Choices::read(b""), None);
    }

    #[test]
    fn the_list_keeps_its_order() {
        let hashes = [InfoHash([9; 20]), InfoHash([1; 20])];
        assert_eq!(read_list(&write_list(hashes.into_iter())), hashes);
        assert_eq!(read_list(b""), []);
    }
}
