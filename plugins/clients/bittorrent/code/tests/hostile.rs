//! Peers that lie, stay silent, or send more than they should.

mod shared;

use std::cell::RefCell;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Duration;

use bytes::Bytes;
use frostwire_dht::bencode::Entry;
use shared::{Fake, NUMBERS, Sample, Stranger, World, content, piece, quiet, version_2};
use wasm_plugin_bittorrent::wire::{Block, Hello, Message, Metadata, Peers};
use wasm_plugin_bittorrent::{Action, BLOCK, Filter, Metainfo, Settings};

const TRACKER: &str = "http://tracker/announce";

fn seconds(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

fn sample() -> Sample {
    Sample::new(&[600_000], 64 * 1024).tracker(TRACKER)
}

/// Starts a client that knows only these peers.
fn world(sample: &Sample, strangers: Vec<Box<dyn Stranger>>) -> (World, Vec<SocketAddr>) {
    let mut world = World::default();
    let strangers = strangers.into_iter().map(|stranger| world.add_boxed(stranger));
    let addresses: Vec<_> = strangers.collect();
    for address in &addresses {
        world.name_peer(sample.hash(), *address);
    }
    world.add(quiet());
    world.start(0, sample.addition());
    (world, addresses)
}

/// Returns a wrong answer to a request.
fn wrong(sample: &Sample, block: Block) -> Message {
    let Message::Piece { piece, begin, content } = piece(sample, block) else { unreachable!() };
    let mut content = content.to_vec();
    content[0] ^= 1;
    Message::Piece { piece, begin, content: content.into() }
}

fn liar(sample: &Sample) -> Fake {
    Fake::honest(sample).answers(|sample, message| match message {
        Message::Request(block) => vec![wrong(sample, block)],
        _ => Vec::new(),
    })
}

fn is_connected(world: &World, sample: &Sample, address: SocketAddr) -> bool {
    world.computers[0].torrent(sample).peers.values().any(|peer| peer.address == address)
}

#[test]
fn a_peer_that_sends_wrong_pieces_is_banned() {
    let sample = sample();
    let (mut world, addresses) = world(&sample, vec![Box::new(liar(&sample))]);
    world.run(seconds(5));
    let torrent = world.computers[0].torrent(&sample);
    assert!(torrent.peers.is_empty() && torrent.contacts.is_banned(addresses[0].ip()));
    assert!(torrent.wasted > 0 && torrent.progress().1 == 0);
    assert!(world.computers[0].disk.is_empty());
    let good = world.add_stranger(Fake::honest(&sample));
    world.name_peer(sample.hash(), good);
    world.wait_for(0, &sample, seconds(2000));
}

#[test]
fn a_liar_between_honest_peers_is_found() {
    // All peers send parts of the same large piece.
    let sample = Sample::new(&[2_000_000], 1024 * 1024).tracker(TRACKER);
    let slow = |sample: &Sample| {
        let sample = sample.clone();
        let waiting: Rc<RefCell<Vec<Block>>> = Rc::default();
        let later = Rc::clone(&waiting);
        Fake::honest(&sample.clone())
            .answers(move |_, message| {
                if let Message::Request(block) = message {
                    waiting.borrow_mut().push(block);
                }
                Vec::new()
            })
            .talks(move || {
                let mut later = later.borrow_mut();
                let count = later.len().min(3);
                later.drain(..count).map(|block| piece(&sample, block)).collect()
            })
    };
    let liar = Fake::honest(&sample).answers(|sample, message| match message {
        // Only a few blocks are wrong.
        Message::Request(block) if block.begin == 5 * BLOCK => vec![wrong(sample, block)],
        Message::Request(block) => vec![piece(sample, block)],
        _ => Vec::new(),
    });
    let strangers: Vec<Box<dyn Stranger>> =
        vec![Box::new(slow(&sample)), Box::new(liar), Box::new(slow(&sample))];
    let (mut world, addresses) = world(&sample, strangers);
    world.wait_for(0, &sample, seconds(600));
    let contacts = &world.computers[0].torrent(&sample).contacts;
    let banned: Vec<_> = addresses.iter().map(|one| contacts.is_banned(one.ip())).collect();
    assert_eq!(banned, [false, true, false]);
}

#[test]
fn silent_peers_do_not_stop_the_download() {
    let sample = sample();
    let mut mute = Fake::honest(&sample);
    mute.handshake = false;
    let idle = Fake::honest(&sample).answers(|_, _| Vec::new());
    let refuses = Fake::honest(&sample).answers(|_, message| match message {
        Message::Request(block) => vec![Message::Reject(block)],
        _ => Vec::new(),
    });
    let strangers: Vec<Box<dyn Stranger>> = vec![Box::new(mute), Box::new(idle), Box::new(refuses)];
    let (mut world, addresses) = world(&sample, strangers);
    world.run(seconds(25));
    assert!(!is_connected(&world, &sample, addresses[0]));
    let good = world.add_stranger(Fake::honest(&sample));
    world.name_peer(sample.hash(), good);
    // Blocks that wait for a silent peer go to another one after a minute.
    world.wait_for(0, &sample, seconds(1900));
}

#[test]
fn peers_that_only_promise_blocks_do_not_keep_them() {
    // At the end of a download, three peers can have a request for the same block.
    let sample = Sample::new(&[40_000], 64 * 1024).tracker(TRACKER);
    let promise = || -> Box<dyn Stranger> {
        let fake = Fake::honest(&sample).answers(|_, _| Vec::new());
        Box::new(fake.talks(|| vec![Message::Unchoke]))
    };
    let (mut world, _) = world(&sample, vec![promise(), promise(), promise()]);
    world.run(seconds(5));
    let good = world.add_stranger(Fake::honest(&sample));
    world.name_peer(sample.hash(), good);
    world.wait_for(0, &sample, seconds(2000));
}

#[test]
fn a_connection_without_a_message_ends() {
    let sample = sample();
    let (mut world, addresses) =
        world(&sample, vec![Box::new(Fake::honest(&sample).greets(vec![Message::HaveNone]))]);
    world.run(seconds(100));
    assert!(is_connected(&world, &sample, addresses[0]));
    world.run(seconds(70));
    assert!(!is_connected(&world, &sample, addresses[0]));
}

/// Sends the same bytes again and again.
struct Flood(Vec<u8>, bool);

impl Stranger for Flood {
    fn start(&mut self) -> Vec<u8> {
        if self.1 { self.0.repeat(20) } else { Vec::new() }
    }
    fn hear(&mut self, _: &[u8]) -> Vec<u8> {
        self.0.repeat(20)
    }
    fn talk(&mut self) -> Vec<u8> {
        self.0.repeat(20)
    }
}

#[test]
fn endless_bytes_end_the_connection() {
    let sample = sample();
    for bytes in [content(10_000, 5), vec![0; 10_000], vec![0xff; 10_000], b"HTTP/1.1 200".to_vec()]
    {
        for is_first in [true, false] {
            let flood = Flood(bytes.clone(), is_first);
            let (mut world, addresses) = world(&sample, vec![Box::new(flood)]);
            world.run(seconds(2));
            assert!(!is_connected(&world, &sample, addresses[0]), "{:?}", &bytes[..4]);
        }
    }
}

#[test]
fn messages_that_make_no_sense_end_the_connection() {
    let sample = sample();
    let block = Block { piece: 0, begin: 0, length: BLOCK };
    let content = Bytes::from(vec![0; BLOCK as usize]);
    let strange = [
        // A block that nobody wants.
        Message::Piece { piece: 0, begin: 0, content: content.clone() },
        Message::Piece { piece: u32::MAX, begin: 1, content },
        Message::Have(10),
        Message::Have(u32::MAX),
        Message::Bitfield(Bytes::from_static(&[0xff])),
        Message::Bitfield(Bytes::from_static(&[0xff, 0xff])),
        Message::Request(Block { piece: 10, ..block }),
        Message::Request(Block { begin: u32::MAX, ..block }),
        Message::Request(Block { length: 0, ..block }),
        Message::Request(Block { length: u32::MAX, ..block }),
        Message::Request(Block { length: 512 * 1024, ..block }),
    ];
    for message in strange {
        let fake = Fake::honest(&sample).greets(vec![message.clone(); 2]);
        let (mut world, addresses) = world(&sample, vec![Box::new(fake)]);
        world.run(seconds(2));
        assert!(!is_connected(&world, &sample, addresses[0]), "{message:?}");
    }
}

#[test]
fn a_flood_of_blocks_does_not_use_memory() {
    let sample = sample();
    let content = Bytes::from(vec![0; BLOCK as usize]);
    let flood = Fake::honest(&sample).answers(move |_, message| match message {
        Message::Request(block) => {
            let Block { piece, begin, .. } = block;
            vec![Message::Piece { piece, begin, content: content.clone() }; 50]
        }
        _ => Vec::new(),
    });
    let (mut world, addresses) = world(&sample, vec![Box::new(flood)]);
    world.run(seconds(3));
    assert!(!is_connected(&world, &sample, addresses[0]));
    // The correct start of a piece can stay for the next peer.
    assert!(world.computers[0].client.memory() <= 64 * 1024);
}

#[test]
fn a_peer_with_wrong_metadata_is_banned() {
    let sample = sample();
    let raw = sample.raw_info();
    let size = u32::try_from(raw.len()).unwrap();
    let hello = |size| {
        let hello = Hello { numbers: NUMBERS, metadata_size: Some(size), ..Hello::default() };
        vec![Message::Hello(hello), Message::HaveAll]
    };
    let part = move |raw: Bytes| {
        move |_: &Sample, message: Message| match message {
            Message::Metadata(Metadata::Request(part)) => {
                vec![Message::Metadata(Metadata::Part { part, size, content: raw.clone() })]
            }
            _ => Vec::new(),
        }
    };
    let mut changed = raw.to_vec();
    changed[20] ^= 1;
    let lies = Fake::honest(&sample).greets(hello(size)).answers(part(changed.into()));
    let short = Fake::honest(&sample).greets(hello(size + 1)).answers(part(raw.clone()));
    let silent = Fake::honest(&sample).greets(hello(u32::MAX));
    let mut world = World::default();
    let addresses = [lies, short, silent].map(|fake| world.add_stranger(fake));
    for address in &addresses {
        world.name_peer(sample.hash(), *address);
    }
    world.add(quiet());
    world.start(0, sample.magnet());
    world.run(seconds(5));
    let torrent = world.computers[0].torrent(&sample);
    assert!(torrent.info.is_none() && torrent.contacts.is_banned(addresses[0].ip()));
    world.add_seed(&sample);
    world.wait_for(0, &sample, seconds(2000));
}

#[test]
fn addresses_of_the_local_network_need_the_permission() {
    let near: Vec<SocketAddr> =
        ["127.0.0.1:22", "192.168.1.1:80", "[::1]:22"].map(|one| one.parse().unwrap()).to_vec();
    let sample = Sample::new(&[100_000], 32 * 1024).tracker("udp://127.0.0.1:53");
    let mut world = World::default();
    world.add_with(Settings { has_table: true, ..quiet() }, Filter::default());
    for address in &near {
        world.name_peer(sample.hash(), *address);
    }
    let hash = world.start(0, sample.addition());
    // A tracker names them, and so does a peer.
    let far: SocketAddr = "1.2.3.4:5".parse().unwrap();
    let client = &mut world.computers[0].client;
    client.work(world.now);
    assert!(client.accept(near[0], world.now).is_none());
    assert!(client.accept(near[1], world.now).is_some(), "no stranger has named it");
    let key = client.accept(far, world.now).unwrap();
    let mut fake = Fake::honest(&sample).greets(vec![
        Message::HaveNone,
        Message::Port(6881),
        Message::Peers(Peers { added: near, dropped: Vec::new() }),
    ]);
    let bytes = fake.start();
    client.received(key, &bytes, world.now);
    world.run(seconds(100));
    let is_near = |address: &&SocketAddr| !Filter::default().allows(**address);
    assert_eq!(world.tried.iter().filter(is_near).count(), 0, "{:?}", world.tried);
    let trackers = world.computers[0].client.torrent(hash).unwrap().trackers.all();
    let message = "The address of the tracker is not allowed";
    assert_eq!(trackers[0].message.as_deref(), Some(message));
}

#[test]
fn a_client_does_not_talk_to_itself() {
    let sample = sample();
    let mut world = World::default();
    let own = world.add(quiet());
    let address = world.computers[own].address;
    world.name_peer(sample.hash(), address);
    world.name_peer(sample.hash(), "10.0.0.1:9999".parse().unwrap());
    // The tracker does not leave the address out for another port.
    world.start(own, sample.addition());
    let link = format!("magnet:?xt=urn:btih:{}&x.pe={address}", Sample::new(&[9], 1024).hash());
    let magnet = wasm_plugin_bittorrent::Magnet::read(&link).unwrap();
    let hash = world.start(own, wasm_plugin_bittorrent::Addition::Magnet(magnet));
    world.run(seconds(10));
    let torrent = world.computers[own].client.torrent(hash).unwrap();
    assert!(torrent.peers.is_empty());
    assert!(!torrent.contacts.has(address));
}

#[test]
fn two_clients_that_connect_at_once_keep_one_connection() {
    let sample = Sample::new(&[2_000_000], 64 * 1024);
    let mut world = World::default();
    let seed = world.add_seed(&sample);
    let other = world.add(quiet());
    world.computers[seed].speed = Some(100_000);
    let link = |port: u8| {
        let link = format!("magnet:?xt=urn:btih:{}&x.pe=10.0.{port}.1:6881", sample.hash());
        wasm_plugin_bittorrent::Addition::Magnet(
            wasm_plugin_bittorrent::Magnet::read(&link).unwrap(),
        )
    };
    world.start(other, link(0));
    let third = world.add(quiet());
    world.start(third, link(0));
    for _ in 0..100 {
        world.run(seconds(1));
        for computer in &world.computers {
            let peers = &computer.torrent(&sample).peers;
            let addresses = peers.values().map(|peer| peer.address.ip());
            let count = addresses.collect::<std::collections::BTreeSet<_>>().len();
            assert!(peers.len() <= count + 1);
        }
    }
    let peers = &world.computers[seed].torrent(&sample).peers;
    assert!(peers.len() <= 2);
}

/// Changes a value of a dictionary.
fn change(entry: &mut Entry, key: &str, change: impl FnOnce(&mut Entry)) {
    let Entry::Dict(fields) = entry else { unreachable!() };
    change(fields.entry(key.into()).or_insert_with(Entry::dict));
}

#[test]
fn a_small_torrent_cannot_name_millions_of_pieces() {
    // All files have the same content, and the torrent contains its hashes only once.
    let content = vec![1; 1000 * 16_384];
    let read = |count: usize| {
        let names: Vec<_> = (0..count).map(|number| number.to_string()).collect();
        let first = version_2(&[(&["a"], &content)], 16_384);
        let Entry::Dict(mut fields) = first else { unreachable!() };
        change(fields.get_mut(&b"info"[..]).unwrap(), "file tree", |tree| {
            let Entry::Dict(files) = tree else { unreachable!() };
            let file = files.remove(&b"a"[..]).unwrap();
            files.extend(names.iter().map(|name| (name.clone().into_bytes(), file.clone())));
        });
        Metainfo::read(&Entry::Dict(fields).encode()).map(|torrent| torrent.info.layout.count())
    };
    assert_eq!(read(200), Ok(200_000));
    assert_eq!(read(300), Err("The torrent is too large".into()));
    assert_eq!(read(20_000), Err("The torrent is too large".into()));
}

#[test]
fn hashes_for_more_or_fewer_pieces_are_refused() {
    let torrent = |layer: usize| {
        let mut torrent = version_2(&[(&["a"], &content(150_000, 2))], 65_536);
        change(&mut torrent, "piece layers", |layers| {
            let Entry::Dict(layers) = layers else { unreachable!() };
            for value in layers.values_mut() {
                let Entry::Str(value) = value else { unreachable!() };
                value.resize(layer, 0);
            }
        });
        Metainfo::read(&torrent.encode())
    };
    assert!(torrent(3 * 32).is_ok());
    for layer in [0, 32, 2 * 32, 3 * 32 - 1, 3 * 32 + 1, 4 * 32, 4_000_000] {
        assert_eq!(torrent(layer).unwrap_err(), "The torrent is damaged", "{layer}");
    }
}

/// Lets a new peer send all these bytes at once.
fn receive(world: &mut World, address: &str, bytes: &[u8]) {
    let client = &mut world.computers[0].client;
    let address = address.parse().ok();
    let key = address.and_then(|address| client.accept(address, world.now));
    client.received(key.unwrap_or_default(), bytes, world.now);
}

#[test]
fn many_greetings_of_a_peer_count_once() {
    let sample = sample();
    let mut world = World::default();
    world.add(quiet());
    world.start(0, sample.addition());
    world.run(seconds(1));
    let greeting = |port| {
        let hello = Hello { numbers: NUMBERS, port: Some(port), ..Hello::default() };
        Message::Hello(hello)
    };
    let greetings = (1..2000).map(greeting).chain([Message::HaveNone]).collect();
    let bytes = Fake::honest(&sample).greets(greetings).start();
    receive(&mut world, "10.7.7.7:5", &bytes);
    let torrent = world.computers[0].torrent(&sample);
    assert_eq!((torrent.contacts.len(), torrent.peers.len()), (1, 1));
    assert!(torrent.contacts.has("10.7.7.7:1".parse().unwrap()));
}

#[test]
fn silent_peers_cannot_keep_the_metadata_away() {
    let sample = sample();
    let hello = |size| {
        let hello = Hello { numbers: NUMBERS, metadata_size: Some(size), ..Hello::default() };
        Message::Hello(hello)
    };
    let mut world = World::default();
    for _ in 0..3 {
        let fake = Fake::honest(&sample).greets(vec![hello(100), Message::HaveAll]);
        let fake = fake.answers(|_, _| Vec::new()).talks(move || vec![hello(100)]);
        let address = world.add_stranger(fake);
        world.name_peer(sample.hash(), address);
    }
    world.add(quiet());
    world.start(0, sample.magnet());
    world.run(seconds(5));
    world.add_seed(&sample);
    world.wait_for(0, &sample, seconds(2000));
}

#[test]
fn many_torrents_share_the_memory_for_others() {
    let samples: Vec<_> = (0..3_u8)
        .map(|number| Sample {
            name: number.to_string(),
            ..Sample::new(&[8 * 1024 * 1024], 1024 * 1024).tracker(TRACKER)
        })
        .collect();
    let mut world = World::default();
    let seed = world.add_seed(&samples[0]);
    for sample in &samples[1..] {
        world.fill_disk(seed, sample);
        world.start_seed(seed, sample);
    }
    for sample in &samples {
        // One byte is enough for the client to read a larger part of the file.
        let offsets = (0..64).map(|part| (part / 8, part % 8 * 128 * 1024));
        let requests = offsets.map(|(piece, begin)| Block { piece, begin, length: 1 });
        let requests: Vec<_> = requests.map(Message::Request).collect();
        let fake = Fake::honest(sample).greets(vec![Message::HaveNone, Message::Interested]);
        let fake = fake.answers(move |_, message| match message {
            Message::Unchoke => requests.clone(),
            _ => Vec::new(),
        });
        let address = world.add_stranger(fake);
        world.name_peer(sample.hash(), address);
        let hash = sample.hash();
        world.computers[seed].client.hurry(hash, world.now);
    }
    world.run(seconds(300));
    for sample in &samples {
        assert!(world.computers[seed].torrent(sample).uploaded >= 64);
    }
    let memory = world.computers[seed].client.memory();
    assert!((8 << 20..=16 << 20).contains(&memory), "{memory}");
}

#[test]
fn a_peer_that_does_not_read_gets_only_a_part_of_the_metadata() {
    let sample = Sample::new(&[20_000_000], 1024).tracker(TRACKER);
    assert!(sample.raw_info().len() > 300_000);
    let requests = (0..40).map(|part| Message::Metadata(Metadata::Request(part % 20)));
    let hello = Message::Hello(Hello { numbers: NUMBERS, ..Hello::default() });
    let messages = [hello, Message::HaveNone].into_iter().chain(requests).collect();
    let fake = Fake::honest(&sample).greets(messages);
    let (mut world, _) = world(&sample, vec![Box::new(fake)]);
    world.computers[0].speed = Some(10);
    world.run(seconds(3));
    let peers = world.computers[0].torrent(&sample).peers.values();
    let unsent: Vec<_> = peers.map(|peer| peer.unsent).collect();
    assert!(unsent.len() == 1 && (64 * 1024..90 * 1024).contains(&unsent[0]), "{unsent:?}");
}

#[test]
fn a_million_requests_do_not_get_a_million_answers() {
    let sample = sample();
    let mut world = World::default();
    world.add(quiet());
    world.start(0, sample.addition());
    world.run(seconds(1));
    let request = Message::Request(Block { piece: 0, begin: 0, length: BLOCK });
    let messages = [vec![Message::HaveNone], vec![request; 1_000_000]].concat();
    let bytes = Fake::honest(&sample).greets(messages).start();
    receive(&mut world, "10.7.7.7:5", &bytes);
    let client = &mut world.computers[0].client;
    let actions = std::iter::from_fn(|| client.next_action());
    let sizes =
        actions.map(|action| if let Action::Send { bytes, .. } = action { bytes.len() } else { 0 });
    let size: usize = sizes.sum();
    assert!((1 << 20..4 << 20).contains(&size), "{size}");
    assert!(world.computers[0].torrent(&sample).peers.is_empty());
}
