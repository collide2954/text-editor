//! Clients that exchange torrents in memory.

mod shared;

use std::collections::BTreeSet;
use std::time::Duration;

use shared::{Fake, Sample, World, quiet};
use wasm_plugin_bittorrent::wire::{Hello, Message};
use wasm_plugin_bittorrent::{Addition, Magnet, Options, Phase, Report, Settings};

const TRACKER: &str = "http://tracker/announce";
const UDP_TRACKER: &str = "udp://tracker:80/announce";

fn seconds(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

#[test]
fn a_torrent_goes_from_one_client_to_another() {
    let sample = Sample::new(&[100_000, 0, 5, 300_000], 32 * 1024).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    world.run(seconds(2));
    let other = world.add(quiet());
    let hash = world.start(other, sample.addition());
    let time = world.wait_for(other, &sample, seconds(20));
    assert!(time < seconds(3), "{time:?}");
    assert_eq!(world.computers[other].reports, [Report::Complete(hash)]);
    world.run(seconds(5));
    let torrent = world.computers[other].torrent(&sample);
    assert_eq!((torrent.downloaded, torrent.wasted), (400_005, 0));
    assert_eq!(world.computers[0].torrent(&sample).uploaded, 400_005);
    // Two clients with everything have nothing to say to each other.
    assert!(torrent.peers.is_empty());
    let events = ["started", "started", "completed"];
    let heard = world.tracker.heard.iter().map(|query| query.split("event=").nth(1).unwrap());
    assert_eq!(heard.collect::<Vec<_>>(), events);
    assert_eq!(world.computers[other].client.memory(), 0);
}

#[test]
fn a_magnet_link_gets_the_torrent_from_peers() {
    for tracker in [TRACKER, UDP_TRACKER] {
        // The metadata has several parts.
        let sample = Sample::new(&[3_000_000], 1024).tracker(tracker);
        assert!(sample.raw_info().len() > 40_000);
        let mut world = World::default();
        world.add_seed(&sample);
        world.run(seconds(2));
        let other = world.add(quiet());
        let hash = world.start(other, sample.magnet());
        assert_eq!(world.computers[other].torrent(&sample).name(), "sample");
        world.wait_for(other, &sample, seconds(60));
        let reports = [Report::Described(hash), Report::Complete(hash)];
        assert_eq!(world.computers[other].reports, reports, "{tracker}");
    }
}

#[test]
fn a_magnet_link_works_without_a_tracker() {
    let sample = Sample::new(&[200_000], 32 * 1024);
    let mut world = World::default();
    let settings = |routers: &[&str]| Settings {
        has_table: true,
        routers: routers.iter().map(|router| ((*router).to_owned(), shared::PORT)).collect(),
        ..quiet()
    };
    // These clients only take part in the hash table, for another torrent.
    let other = Sample::new(&[1], 1024);
    for _ in 0..8 {
        let node = world.add(settings(&["10.0.0.1"]));
        world.start(node, other.addition());
    }
    let seed = world.add(settings(&["10.0.0.1"]));
    world.fill_disk(seed, &sample);
    world.start_seed(seed, &sample);
    world.run(seconds(30));
    let last = world.add(settings(&["10.0.0.1"]));
    world.start(last, sample.magnet());
    // The first lookup waits for the first nodes, and not for the next try after a minute.
    world.wait_for(last, &sample, seconds(20));
    assert!(world.computers[last].client.nodes() > 3);
}

#[test]
fn a_private_torrent_asks_only_its_trackers() {
    let sample = Sample::new(&[200_000], 32 * 1024).tracker(TRACKER).private();
    let mut world = World::default();
    let settings = || Settings {
        has_table: true,
        routers: vec![("10.0.0.1".into(), shared::PORT)],
        ..quiet()
    };
    for number in 0..3 {
        let computer = world.add(settings());
        if number == 0 {
            world.fill_disk(computer, &sample);
            world.start_seed(computer, &sample);
        } else {
            world.start(computer, sample.addition());
        }
    }
    world.tracker.fails = true;
    world.run(seconds(200));
    assert!(world.computers.iter().all(|computer| computer.client.nodes() == 0));
    assert!(world.tried.is_empty(), "{:?}", world.tried);
    world.tracker.fails = false;
    world.wait_for(1, &sample, seconds(1000));
}

#[test]
fn peers_learn_about_others_from_each_other() {
    let sample = Sample::new(&[2_000_000], 32 * 1024).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    world.computers[0].speed = Some(50_000);
    world.run(seconds(2));
    for _ in 0..2 {
        let other = world.add(quiet());
        world.start(other, sample.addition());
        world.run(seconds(1));
    }
    // The third one knows only the first one.
    let third = world.add(quiet());
    let link = format!("magnet:?xt=urn:btih:{}&x.pe=10.0.0.1:{}", sample.hash(), shared::PORT);
    world.start(third, Addition::Magnet(Magnet::read(&link).unwrap()));
    world.wait(seconds(90), |world| world.computers[third].torrent(&sample).peers.len() == 3);
}

#[test]
fn many_clients_share_the_work() {
    let sample = Sample::new(&[4_000_000], 64 * 1024).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    world.computers[0].speed = Some(400_000);
    world.run(seconds(2));
    let others: Vec<_> = (0..8).map(|_| world.add(quiet())).collect();
    for other in &others {
        world.computers[*other].speed = Some(400_000);
        world.start(*other, sample.addition());
    }
    for other in &others {
        world.wait_for(*other, &sample, seconds(120));
    }
    // One after the other would need 80 seconds. The first client sends little more than one copy.
    assert!(world.now < seconds(30), "{:?}", world.now);
    let uploaded = world.computers[0].torrent(&sample).uploaded;
    assert!(uploaded < 8_000_000, "{uploaded}");
    let wasted: u64 = others.iter().map(|one| world.computers[*one].torrent(&sample).wasted).sum();
    assert!(wasted < 1_600_000, "{wasted}");
}

#[test]
fn a_speed_limit_holds() {
    let sample = Sample::new(&[2_000_000], 64 * 1024).tracker(TRACKER);
    for (down, up) in [(Some(100_000), None), (None, Some(100_000))] {
        let mut world = World::default();
        let seed = world.add_seed(&sample);
        world.computers[seed].client.set(Settings { up, ..quiet() }, world.now);
        world.run(seconds(2));
        let other = world.add(Settings { down, ..quiet() });
        world.start(other, sample.addition());
        let time = world.wait_for(other, &sample, seconds(60));
        assert!(seconds(17) < time && time < seconds(24), "{down:?} {up:?}: {time:?}");
    }
}

#[test]
fn a_stopped_torrent_continues_where_it_was() {
    let sample = Sample::new(&[1_000_000, 1_000_000], 64 * 1024).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    world.computers[0].speed = Some(200_000);
    world.run(seconds(2));
    let other = world.add(quiet());
    let hash = world.start(other, sample.magnet());
    world.run(seconds(5));
    world.computers[other].client.pause(hash, world.now);
    world.run(seconds(5));
    assert!(world.tracker.heard.last().unwrap().contains("event=stopped"));
    let torrent = world.computers[other].torrent(&sample);
    let (size, done) = torrent.progress();
    assert!(size == 2_000_000 && done > 500_000 && done < size, "{done}");
    assert!(torrent.peers.is_empty() && matches!(torrent.phase, Phase::Paused));
    assert_eq!(world.computers[other].client.timeout(), None);
    // A paused torrent stays paused after a restart.
    world.restart(other, quiet(), false);
    world.run(seconds(5));
    assert_eq!(world.computers[other].torrent(&sample).progress().1, done);
    world.computers[other].client.resume(hash, world.now);
    world.run(seconds(2));
    // A running one continues, also after a sudden end.
    for is_sudden in [false, true] {
        world.restart(other, quiet(), is_sudden);
        world.run(seconds(1));
        assert!(world.computers[other].torrent(&sample).progress().1 >= done, "{is_sudden}");
    }
    world.wait_for(other, &sample, seconds(60));
    let torrent = world.computers[other].torrent(&sample);
    assert!(torrent.downloaded < 3_000_000, "{}", torrent.downloaded);
    assert_eq!(world.computers[other].disk.len(), 2);
}

#[test]
fn files_that_changed_between_two_starts_are_downloaded_again() {
    let sample = Sample::new(&[300_000, 300_000, 300_000], 64 * 1024).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    world.run(seconds(2));
    let other = world.add(quiet());
    let hash = world.start(other, sample.addition());
    world.wait_for(other, &sample, seconds(20));
    let computer = &mut world.computers[other];
    computer.disk.get_mut("sample/0.bin").unwrap().clear();
    computer.disk.get_mut("sample/2.bin").unwrap().truncate(150_000);
    world.restart(other, quiet(), false);
    world.wait_for(other, &sample, seconds(60));
    // Only a check finds a change inside of a file.
    world.computers[other].disk.get_mut("sample/1.bin").unwrap()[150_000] ^= 1;
    world.computers[other].client.check(hash, world.now);
    world.wait_for(other, &sample, seconds(60));
    let downloaded = world.computers[other].torrent(&sample).downloaded;
    assert!((1_400_000..1_600_000).contains(&downloaded), "{downloaded}");
}

#[test]
fn only_the_selected_files_are_written() {
    let sample = Sample::new(&[100_000, 100_000, 100_000], 64 * 1024).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    world.run(seconds(2));
    let other = world.add(quiet());
    let options = Options { skipped: BTreeSet::from([0, 2]), ..Options::default() };
    let hash = world.computers[other].client.add(sample.addition(), options, world.now).unwrap();
    world.wait(seconds(20), |world| world.computers[other].torrent(&sample).is_complete());
    world.run(seconds(1));
    let computer = &world.computers[other];
    assert_eq!(computer.disk.keys().collect::<Vec<_>>(), ["sample/1.bin"]);
    assert_eq!(computer.disk["sample/1.bin"], sample.files[1].1);
    assert_eq!(computer.reports, [Report::Complete(hash)]);
    // The pieces at the edges are not whole on this disk, so others cannot get them.
    let third = world.add(quiet());
    world.computers[0].client.pause(hash, world.now);
    world.start(third, sample.addition());
    world.run(seconds(40));
    let torrent = world.computers[third].torrent(&sample);
    assert_eq!(torrent.peers.values().next().unwrap().bits.as_ref().unwrap().set(), 1);
    // The rest arrives when the user selects it.
    world.computers[0].client.resume(hash, world.now);
    world.computers[other].client.select(hash, BTreeSet::new(), world.now);
    world.wait_for(other, &sample, seconds(120));
    assert_eq!(world.computers[other].reports.len(), 2);
}

#[test]
fn a_client_stops_when_it_has_given_enough() {
    let sample = Sample::new(&[500_000], 64 * 1024).tracker(TRACKER);
    let mut world = World::default();
    let seed = world.add_seed(&sample);
    let hash = sample.hash();
    world.computers[seed].client.set(Settings { ratio: Some(200), ..quiet() }, world.now);
    world.run(seconds(2));
    for _ in 0..3 {
        let other = world.add(quiet());
        world.start(other, sample.addition());
        world.wait_for(other, &sample, seconds(60));
        let now = world.now;
        world.computers[other].client.pause(hash, now);
        world.run(seconds(2));
        if !world.computers[seed].reports.is_empty() {
            break;
        }
    }
    let computer = &mut world.computers[seed];
    assert_eq!(computer.reports, [Report::Shared(hash)]);
    assert!(matches!(computer.torrent(&sample).phase, Phase::Paused));
    assert_eq!(computer.torrent(&sample).uploaded, 1_000_000);
    // The user can continue it beyond the ratio.
    computer.client.resume(hash, world.now);
    world.run(seconds(10));
    assert!(matches!(world.computers[seed].torrent(&sample).phase, Phase::Running));
}

#[test]
fn a_full_disk_stops_the_torrent() {
    let sample = Sample::new(&[1_000_000], 64 * 1024).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    world.run(seconds(2));
    let other = world.add(quiet());
    world.computers[other].space = Some(500_000);
    let hash = world.start(other, sample.addition());
    let message = "There is no space on the disk".to_owned();
    world.wait(seconds(20), |world| !world.computers[other].reports.is_empty());
    assert_eq!(world.computers[other].reports, [Report::Failed(hash, message)]);
    assert!(world.computers[other].torrent(&sample).peers.is_empty());
    world.computers[other].space = None;
    world.computers[other].client.resume(hash, world.now);
    world.wait_for(other, &sample, seconds(60));
}

#[test]
fn a_removed_torrent_leaves_nothing() {
    let sample = Sample::new(&[300_000], 64 * 1024).tracker(TRACKER);
    for deletes in [false, true] {
        let mut world = World::default();
        world.add_seed(&sample);
        world.run(seconds(2));
        let other = world.add(quiet());
        let hash = world.start(other, sample.addition());
        world.wait_for(other, &sample, seconds(20));
        world.computers[other].client.remove(hash, deletes, world.now);
        world.run(seconds(5));
        let computer = &world.computers[other];
        assert_eq!(computer.disk.is_empty(), deletes);
        assert_eq!(computer.saved.keys().collect::<Vec<_>>(), ["torrents"]);
        assert_eq!(computer.client.torrents().count(), 0);
        assert!(world.computers[0].torrent(&sample).peers.is_empty());
    }
}

#[test]
fn a_client_never_uses_more_connections_than_allowed() {
    let sample = Sample::new(&[3_000_000], 64 * 1024).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    world.computers[0].speed = Some(100_000);
    world.run(seconds(2));
    for _ in 0..12 {
        let other = world.add(Settings { connections: 4, connections_each: 4, ..quiet() });
        world.start(other, sample.addition());
    }
    for _ in 0..30 {
        world.run(seconds(1));
        for computer in &world.computers[1..] {
            assert!(computer.torrent(&sample).peers.len() <= 4);
        }
    }
}

#[test]
fn a_file_that_is_already_there_is_checked() {
    let sample = Sample::new(&[500_000], 64 * 1024).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    world.run(seconds(2));
    let other = world.add(quiet());
    world.fill_disk(other, &sample);
    world.computers[other].disk.get_mut("sample/0.bin").unwrap()[100_000] ^= 1;
    world.start_seed(other, &sample);
    world.wait_for(other, &sample, seconds(20));
    assert_eq!(world.computers[other].torrent(&sample).downloaded, 64 * 1024);
}

#[test]
fn a_magnet_link_waits_for_the_user() {
    let sample = Sample::new(&[200_000], 32 * 1024).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    let other = world.add(quiet());
    let options = Options { waits: true, ..Options::default() };
    let hash = world.computers[other].client.add(sample.magnet(), options, world.now).unwrap();
    let is_described = |world: &World| !world.computers[other].reports.is_empty();
    world.wait(seconds(60), is_described);
    world.run(seconds(60));
    let torrent = world.computers[other].torrent(&sample);
    assert_eq!(world.computers[other].reports, [Report::Described(hash)]);
    assert!(matches!(torrent.phase, Phase::Paused) && torrent.place().is_none());
    assert!(torrent.info.is_some() && torrent.peers.is_empty());
    assert!(world.computers[other].disk.is_empty(), "no file is there before the answer");
    world.restart(other, quiet(), false);
    world.run(seconds(10));
    assert!(world.computers[other].disk.is_empty());
    let now = world.now;
    world.computers[other].client.resume(hash, now);
    world.wait_for(other, &sample, seconds(60));
}

#[test]
fn only_pieces_that_are_safe_count_after_a_crash() {
    let sample = Sample::new(&[3_000_000, 0, 5], 16 * 1024).tracker(TRACKER);
    let mut world = World::default();
    let seed = world.add_seed(&sample);
    world.computers[seed].speed = Some(40_000);
    let other = world.add(quiet());
    world.start(other, sample.addition());
    world.run(seconds(40));
    let before = world.computers[other].torrent(&sample).progress().1;
    world.restart(other, quiet(), true);
    let after = world.computers[other].torrent(&sample).progress().1;
    assert!(0 < after && after < before, "{after} of {before} bytes were safe");
    world.wait_for(other, &sample, seconds(120));
}

#[test]
fn a_crash_after_the_start_does_not_create_a_second_folder() {
    let sample = Sample::new(&[3_000_000], 16 * 1024).tracker(TRACKER);
    let mut world = World::default();
    let other = world.add(quiet());
    world.start(other, sample.addition());
    world.run(seconds(1));
    world.restart(other, quiet(), true);
    assert_eq!(world.computers[other].torrent(&sample).place(), Some("sample"));
}

#[test]
fn a_download_that_is_too_large_does_not_start() {
    let sample = Sample::new(&[200_000, 100_000], 50_000).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    let other = world.add(quiet());
    world.computers[other].room = 250_000;
    let hash = world.start(other, sample.addition());
    world.run(seconds(20));
    let message = "The disk has only 244k for the missing 293k";
    assert_eq!(world.computers[other].reports, [Report::Failed(hash, message.into())]);
    assert!(world.computers[other].disk.is_empty());
    // The user selects less.
    let now = world.now;
    world.computers[other].client.select(hash, [1].into(), now);
    world.computers[other].client.resume(hash, now);
    world.wait(seconds(60), |world| world.computers[other].torrent(&sample).is_complete());
    assert_eq!(world.computers[other].finished, ["sample/0.bin".to_owned()].into());
}

#[test]
fn a_moved_file_is_not_downloaded_again_without_the_user() {
    let sample = Sample::new(&[200_000], 32 * 1024).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    let other = world.add(quiet());
    let hash = world.start(other, sample.addition());
    world.wait_for(other, &sample, seconds(60));
    world.computers[other].disk.clear();
    world.computers[other].finished.clear();
    world.restart(other, quiet(), false);
    world.run(seconds(60));
    assert!(world.computers[other].disk.is_empty());
    assert!(matches!(world.computers[other].torrent(&sample).phase, Phase::Failed(_)));
    let now = world.now;
    world.computers[other].client.check(hash, now);
    world.wait_for(other, &sample, seconds(60));
}

#[test]
fn a_description_that_is_too_large_is_told() {
    let sample = Sample::new(&[100], 1024).tracker(TRACKER);
    let mut world = World::default();
    let large = Fake::honest(&sample).greets(vec![Message::Hello(Hello {
        numbers: shared::NUMBERS,
        metadata_size: Some(6 * 1024 * 1024),
        ..Hello::default()
    })]);
    let address = world.add_stranger(large);
    world.name_peer(sample.hash(), address);
    let other = world.add(quiet());
    world.start(other, sample.magnet());
    world.run(seconds(10));
    let message = "The description of the torrent has 6.0M, but 4.0M is the maximum";
    let torrent = world.computers[other].torrent(&sample);
    assert_eq!(torrent.obstacle.as_deref(), Some(message));
    assert!(matches!(torrent.phase, Phase::Running), "another peer can have a correct one");
}

#[test]
fn a_check_does_not_start_a_paused_torrent() {
    let sample = Sample::new(&[300_000], 64 * 1024).tracker(TRACKER);
    let mut world = World::default();
    world.add_seed(&sample);
    let other = world.add(quiet());
    let hash = world.start(other, sample.addition());
    world.wait_for(other, &sample, seconds(20));
    world.run(seconds(1));
    world.computers[other].client.pause(hash, world.now);
    world.computers[other].disk.get_mut("sample/0.bin").unwrap()[0] ^= 1;
    world.computers[other].client.check(hash, world.now);
    world.run(seconds(20));
    let torrent = world.computers[other].torrent(&sample);
    assert!(matches!(torrent.phase, Phase::Paused), "{:?}", torrent.phase);
    assert_eq!(torrent.progress(), (300_000, 300_000 - 64 * 1024));
    world.computers[other].client.resume(hash, world.now);
    world.wait_for(other, &sample, seconds(20));
}
