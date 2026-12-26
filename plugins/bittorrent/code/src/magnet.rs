//! Magnet links, which name a torrent by its hash.

use std::net::SocketAddr;

use text_editor_interface::text::plain_name;
use url::Url;

use crate::hash::InfoHash;
use crate::metainfo::limit_trackers;

/// The number of peers that a link can name.
const MOST_PEERS: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Magnet {
    pub hash: InfoHash,
    /// The name until the torrent has arrived from a peer. Another person has chosen it.
    pub name: Option<String>,
    pub trackers: Vec<Vec<String>>,
    pub peers: Vec<SocketAddr>,
}

impl Magnet {
    pub fn read(link: &str) -> Result<Self, String> {
        let url = Url::parse(link.trim()).ok().filter(|url| url.scheme() == "magnet");
        let url = url.ok_or("This is not a magnet link")?;
        let (mut hash, mut is_v2) = (None, false);
        let (mut name, mut trackers, mut peers) = (None, Vec::new(), Vec::new());
        for (key, value) in url.query_pairs() {
            // Several values can have numbers, as in `xt.1`.
            match key.split('.').next().unwrap_or_default() {
                "xt" => {
                    let old = value.strip_prefix("urn:btih:").and_then(InfoHash::read);
                    hash = hash.or(old);
                    is_v2 |= value.starts_with("urn:btmh:");
                }
                "dn" if !value.trim().is_empty() => name = Some(plain_name(value.trim())),
                "tr" if !value.is_empty() => trackers.push(vec![value.trim().to_owned()]),
                "x" if key == "x.pe" && peers.len() < MOST_PEERS => {
                    peers.extend(value.parse::<SocketAddr>());
                }
                _ => {}
            }
        }
        limit_trackers(&mut trackers);
        match hash {
            Some(hash) => Ok(Self { hash, name, trackers, peers }),
            None if is_v2 => Err("A link to a torrent of version 2 is not supported yet".into()),
            None => Err("The link does not name a torrent".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const HASH: &str = "c12fe1c06bba254a9dc9f519b335aa7c1367a88a";

    #[test]
    fn a_link_has_a_name_trackers_and_peers() {
        let link = format!(
            " magnet:?xt=urn:btih:{HASH}&dn=My+plan%20%C3%A9&tr=http%3A%2F%2Fa.example%2Fannounce%3Fk%3D1\
             &tr.1=udp://b.example:80&tr=udp://b.example:80&x.pe=10.0.0.1:5&x.pe=[2001:db8::1]:6&x.pe=no "
        );
        let magnet = Magnet::read(&link).unwrap();
        assert_eq!(magnet.hash.to_string(), HASH);
        assert_eq!(magnet.name.as_deref(), Some("My plan \u{e9}"));
        assert_eq!(magnet.trackers, [["http://a.example/announce?k=1"], ["udp://b.example:80"]]);
        let peers = ["10.0.0.1:5", "[2001:db8::1]:6"].map(|peer| peer.parse().unwrap());
        assert_eq!(magnet.peers, peers);
    }

    #[test]
    fn a_link_for_both_versions_uses_the_first_one() {
        let long = "1220caf1e1c30e81cb361b9ee167c4aa64228a7fa4fa9f6105232b28ad099f3a302e";
        let link = format!("magnet:?xt=urn:btmh:{long}&xt=urn:btih:{HASH}");
        assert_eq!(Magnet::read(&link).unwrap().hash.to_string(), HASH);
        let error = Magnet::read(&format!("magnet:?xt=urn:btmh:{long}")).unwrap_err();
        assert_eq!(error, "A link to a torrent of version 2 is not supported yet");
    }

    #[test]
    fn other_links_are_refused() {
        for link in ["", "https://a.example", HASH, "/home/anna/plan.torrent"] {
            assert_eq!(Magnet::read(link).unwrap_err(), "This is not a magnet link", "{link}");
        }
        for link in ["magnet:?dn=a", "magnet:?xt=urn:btih:abc", "magnet:"] {
            assert_eq!(Magnet::read(link).unwrap_err(), "The link does not name a torrent");
        }
    }

    #[test]
    fn a_name_cannot_change_the_line() {
        let link = format!("magnet:?xt=urn:btih:{HASH}&dn=a%0Ab%E2%80%AEc");
        assert_eq!(Magnet::read(&link).unwrap().name.as_deref(), Some("a bc"));
    }

    proptest! {
        #[test]
        fn no_link_is_a_panic(rest in "\\PC*") {
            let _ = Magnet::read(&format!("magnet:?{rest}"));
            let _ = Magnet::read(&rest);
        }
    }
}
