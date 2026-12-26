//! The addresses of this computer and of the local network. The host and the plugins use the same
//! list.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Whether an address is on this computer.
pub fn is_own(address: IpAddr) -> bool {
    any(address, |address| match address {
        IpAddr::V4(address) => address.is_loopback() || address.octets()[0] == 0,
        IpAddr::V6(address) => address.is_loopback() || address.is_unspecified(),
    })
}

/// Whether an address is in the local network, or can mean several computers in it.
pub fn is_near(address: IpAddr) -> bool {
    any(address, |address| match address {
        IpAddr::V4(address) => {
            // Providers use this range between their customers and the internet.
            let is_shared = address.octets()[0] == 100 && address.octets()[1] & 0xc0 == 64;
            let is_group = address.is_multicast() || address.is_broadcast();
            address.is_private() || address.is_link_local() || is_shared || is_group
        }
        IpAddr::V6(address) => {
            let is_old_local = address.segments()[0] & 0xffc0 == 0xfec0;
            address.is_unique_local()
                || address.is_unicast_link_local()
                || address.is_multicast()
                || is_old_local
        }
    })
}

/// Tests an address, and also the address of version 4 in one of version 6.
fn any(address: IpAddr, test: fn(IpAddr) -> bool) -> bool {
    let address = address.to_canonical();
    test(address) || inner(address).is_some_and(|inner| test(inner.into()))
}

/// Returns the address of version 4 in one of version 6, for the ways between the two versions.
fn inner(address: IpAddr) -> Option<Ipv4Addr> {
    let IpAddr::V6(address) = address else { return None };
    let from = |high: u16, low: u16| Ipv4Addr::from(u32::from(high) << 16 | u32::from(low));
    match address.segments() {
        _ if address == Ipv6Addr::LOCALHOST => None,
        // NAT64, and the old form for a computer with both versions.
        [0x64, 0xff9b, 0, 0, 0, 0, high, low] | [0, 0, 0, 0, 0, 0, high, low] => {
            Some(from(high, low))
        }
        // 6to4.
        [0x2002, high, low, ..] => Some(from(high, low)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_address_has_one_place() {
        let own = [
            "127.0.0.1",
            "127.8.0.1",
            "0.0.0.0",
            "::1",
            "::",
            "::ffff:127.0.0.1",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::1",
        ];
        let near = [
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "239.255.255.250",
            "255.255.255.255",
            "fe80::1",
            "fd00::1",
            "fc00::1",
            "fec0::1",
            "ff02::1",
            "::ffff:192.168.1.1",
            "::192.168.1.1",
            "64:ff9b::10.0.0.1",
            "2002:c0a8:101::1",
        ];
        let far = [
            "1.1.1.1",
            "172.32.0.1",
            "100.128.0.1",
            "149.154.167.50",
            "2606:4700::1111",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:808:808::1",
        ];
        for (addresses, place) in
            [(&own[..], (true, false)), (&near, (false, true)), (&far, (false, false))]
        {
            for address in addresses {
                let address = address.parse().unwrap();
                assert_eq!((is_own(address), is_near(address)), place, "{address}");
            }
        }
    }
}
