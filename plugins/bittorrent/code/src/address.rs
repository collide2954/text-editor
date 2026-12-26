//! The addresses that a torrent can name.

use std::net::{IpAddr, SocketAddr};

use text_editor_interface::address::{is_near, is_own};

/// Decides which addresses the client uses. Trackers, peers and the hash table name most of them.
#[derive(Clone, Copy, Debug, Default)]
pub struct Filter {
    /// Whether addresses of this computer and of the local network are allowed.
    pub is_local_allowed: bool,
}

impl Filter {
    pub fn allows(self, address: SocketAddr) -> bool {
        address.port() != 0
            && is_usable(address.ip())
            && (self.is_local_allowed || !(is_own(address.ip()) || is_near(address.ip())))
    }

    /// Whether a computer with this address can open a connection. It can be in the local network,
    /// because no stranger has chosen the address.
    pub fn accepts(self, address: SocketAddr) -> bool {
        self.is_local_allowed || !is_own(address.ip())
    }
}

/// Whether an address can be the one of another computer.
fn is_usable(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(address) => {
            let is_reserved = address.octets()[0] >= 240 || address.octets()[0] == 0;
            !is_reserved && !address.is_multicast() && !address.is_broadcast()
        }
        IpAddr::V6(address) => !address.is_multicast() && !address.is_unspecified(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_addresses_need_the_permission() {
        for address in ["127.0.0.1:80", "192.168.1.1:80", "[::1]:80", "[fd00::1]:80"] {
            let address = address.parse().unwrap();
            assert!(!Filter::default().allows(address), "{address}");
            assert!(Filter { is_local_allowed: true }.allows(address), "{address}");
            assert_eq!(Filter::default().accepts(address), is_near(address.ip()), "{address}");
        }
    }

    #[test]
    fn some_addresses_are_never_used() {
        let never = [
            "0.0.0.0:80",
            "0.1.2.3:80",
            "224.0.0.1:80",
            "255.255.255.255:80",
            "240.0.0.1:80",
            "[::]:80",
            "[ff02::1]:80",
            "1.1.1.1:0",
        ];
        for address in never {
            assert!(
                !Filter { is_local_allowed: true }.allows(address.parse().unwrap()),
                "{address}"
            );
        }
        for address in ["1.1.1.1:80", "[2606:4700::1111]:6881", "[2002:0101:0101::1]:5"] {
            assert!(Filter::default().allows(address.parse().unwrap()), "{address}");
        }
    }
}
