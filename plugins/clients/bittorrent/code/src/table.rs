//! The part of this client in the distributed hash table, which finds peers without a tracker.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use frostwire_dht::announce_flags::AnnounceFlags;
use frostwire_dht::dht_state::DhtState;
use frostwire_dht::events::{Event, OpId};
use frostwire_dht::rng::Rng;
use frostwire_dht::settings::DhtSettings;
use frostwire_dht::sha1_hash::Sha1Hash;
use frostwire_dht::time::Time;
use frostwire_dht::tracker::{Dht, SocketId};

use crate::address::Filter;
use crate::hash::InfoHash;

/// The number of nodes that have to report the same address of this computer.
const VOTES: usize = 5;
const MOST_ADDRESSES: usize = 100;

/// The random numbers of the client for the hash table.
#[derive(Debug)]
struct Random(fastrand::Rng);

impl Rng for Random {
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        self.0.fill(dest);
    }
}

pub struct Table {
    dht: Dht,
    v4: SocketId,
    v6: SocketId,
    port: u16,
    lookups: BTreeMap<OpId, InfoHash>,
    /// The nodes that report each address of this computer.
    seen_as: BTreeMap<IpAddr, BTreeSet<IpAddr>>,
}

impl std::fmt::Debug for Table {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Table").field("nodes", &self.nodes()).finish_non_exhaustive()
    }
}

impl Table {
    /// Creates the part of this client. `state` is the output of [`Table::save`] or empty.
    pub fn new(
        port: u16,
        filter: Filter,
        state: &[u8],
        random: &mut fastrand::Rng,
        now: Duration,
    ) -> Self {
        // The computers of a local network often are in the same range of addresses.
        let is_open = !filter.is_local_allowed;
        let settings = DhtSettings {
            ignore_dark_internet: is_open,
            restrict_routing_ips: is_open,
            restrict_search_ips: is_open,
            ..DhtSettings::default()
        };
        let state = DhtState::load(state).unwrap_or_default();
        let random = Box::new(Random(random.fork()));
        let mut dht = Dht::builder(settings).state(state).rng(random).build();
        let is_blocked = move |address| !filter.allows(SocketAddr::new(address, 1));
        dht.set_ip_filter(Some(Arc::new(is_blocked)));
        let time = Time::from_duration(now);
        let v4 = dht.add_socket((Ipv4Addr::UNSPECIFIED, port).into(), None, time);
        let v6 = dht.add_socket((Ipv6Addr::UNSPECIFIED, port).into(), None, time);
        dht.start(time);
        Self { dht, v4, v6, port, lookups: BTreeMap::new(), seen_as: BTreeMap::new() }
    }

    /// Returns the number of known nodes.
    pub fn nodes(&self) -> usize {
        let nodes = [self.v4, self.v6].map(|socket| self.dht.node(socket));
        nodes.into_iter().flatten().map(|node| node.size().0).sum()
    }

    /// Returns the known nodes for the next start.
    pub fn save(&self) -> Vec<u8> {
        self.dht.state().encode()
    }

    /// Adds the first nodes, which know others.
    pub fn enter(&mut self, nodes: &[SocketAddr], now: Duration) {
        self.dht.bootstrap(nodes, Time::from_duration(now));
    }

    /// Adds a node that a peer or a torrent has named.
    pub fn add(&mut self, node: SocketAddr, now: Duration) {
        self.dht.add_node(node, Time::from_duration(now));
    }

    /// Requests the peers of a torrent, and announces this client if `announces`.
    pub fn look_up(&mut self, hash: InfoHash, announces: bool, is_seed: bool, now: Duration) {
        let (target, now) = (Sha1Hash(hash.0), Time::from_duration(now));
        let flags = if is_seed { AnnounceFlags::SEED } else { AnnounceFlags::EMPTY };
        let lookup = if announces {
            self.dht.announce(target, self.port, flags, now)
        } else {
            self.dht.get_peers(target, now)
        };
        self.lookups.insert(lookup, hash);
    }

    pub fn poll(&mut self, now: Duration) {
        self.dht.poll(Time::from_duration(now));
    }

    pub fn timeout(&self) -> Option<Duration> {
        self.dht.next_timeout().map(Time::as_duration)
    }

    pub fn receive(&mut self, from: SocketAddr, bytes: &[u8], now: Duration) {
        let socket = if from.is_ipv4() { self.v4 } else { self.v6 };
        self.dht.incoming_packet(socket, from, bytes, Time::from_duration(now));
    }

    /// Returns the next message to send.
    pub fn send(&mut self) -> Option<(SocketAddr, Vec<u8>)> {
        self.dht.poll_transmit().map(|datagram| (datagram.to, datagram.payload))
    }

    /// Returns the next peers that the table has found.
    pub fn found(&mut self, now: Duration) -> Option<(InfoHash, Vec<SocketAddr>)> {
        while let Some(event) = self.dht.poll_event() {
            match event {
                Event::Operation { op, result } => {
                    let hash = self.lookups.get(&op).copied();
                    if let (Some(hash), Event::GetPeersReply { peers, .. }) = (hash, *result) {
                        return Some((hash, peers));
                    }
                }
                Event::OperationDone { op }
                | Event::OperationRejected { op, .. }
                | Event::OperationCancelled { op } => drop(self.lookups.remove(&op)),
                Event::ExternalAddress { addr, source } => self.vote(addr, source, now),
                _ => {}
            }
        }
        None
    }

    /// Uses an address of this computer when enough nodes agree. The ID in the table depends on it.
    fn vote(&mut self, address: IpAddr, source: IpAddr, now: Duration) {
        if self.seen_as.len() >= MOST_ADDRESSES && !self.seen_as.contains_key(&address) {
            self.seen_as.clear();
        }
        let sources = self.seen_as.entry(address).or_default();
        if sources.insert(source) && sources.len() == VOTES {
            let socket = if address.is_ipv4() { self.v4 } else { self.v6 };
            self.dht.set_external_address(socket, address, Time::from_duration(now));
        }
        if sources.len() > VOTES * 4 {
            self.seen_as.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(filter: Filter, count: u8) -> Vec<(SocketAddr, Table)> {
        let mut random = fastrand::Rng::with_seed(7);
        let addresses = (1..=count).map(|last| SocketAddr::from(([10, 0, last, 1], 6881)));
        let mut tables: Vec<_> = addresses
            .map(|address| (address, Table::new(6881, filter, &[], &mut random, Duration::ZERO)))
            .collect();
        let first = tables[0].0;
        tables.iter_mut().skip(1).for_each(|(_, table)| table.enter(&[first], Duration::ZERO));
        tables
    }

    /// Lets the tables exchange messages, and returns the peers that each one has found.
    fn run(tables: &mut [(SocketAddr, Table)], from: u64, to: u64) -> Vec<Vec<SocketAddr>> {
        let mut found = vec![Vec::new(); tables.len()];
        for step in from * 10..to * 10 {
            let now = Duration::from_millis(step * 100);
            for index in 0..tables.len() {
                let (own, table) = &mut tables[index];
                let own = *own;
                table.poll(now);
                while let Some((_, peers)) = table.found(now) {
                    found[index].extend(peers);
                }
                while let Some((to, bytes)) = tables[index].1.send() {
                    if let Some((_, other)) = tables.iter_mut().find(|(address, _)| *address == to)
                    {
                        other.receive(own, &bytes, now);
                    }
                }
            }
        }
        found
    }

    #[test]
    fn a_peer_is_found_without_a_tracker() {
        let mut tables = network(Filter { is_local_allowed: true }, 12);
        run(&mut tables, 0, 120);
        assert!(tables.iter().all(|(_, table)| table.nodes() > 3));
        let hash = InfoHash([0x5a; 20]);
        tables[4].1.look_up(hash, true, true, Duration::from_mins(2));
        run(&mut tables, 120, 150);
        tables[9].1.look_up(hash, false, false, Duration::from_secs(150));
        let found = run(&mut tables, 150, 180);
        assert_eq!(found[9], [tables[4].0]);
        assert!(tables[9].1.lookups.is_empty());
        let mut random = fastrand::Rng::with_seed(8);
        let (filter, now) = (Filter { is_local_allowed: true }, Duration::ZERO);
        let again = Table::new(6881, filter, &tables[9].1.save(), &mut random, now);
        tables[9].1 = again;
        run(&mut tables, 180, 210);
        assert!(tables[9].1.nodes() > 3);
    }

    #[test]
    fn local_nodes_are_not_asked_without_the_permission() {
        let mut tables = network(Filter::default(), 3);
        for (_, table) in &mut tables {
            table.add("192.168.1.1:53".parse().unwrap(), Duration::ZERO);
            table.add("127.0.0.1:53".parse().unwrap(), Duration::ZERO);
        }
        for (_, table) in &mut tables {
            table.poll(Duration::from_secs(1));
            assert_eq!(table.send(), None);
        }
    }
}
