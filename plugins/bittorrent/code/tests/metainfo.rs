//! Torrent files, also damaged and hostile ones.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod shared;

use frostwire_dht::bencode::Entry;
use proptest::prelude::*;
use shared::{Sample, content, version_2};
use wasm_plugin_bittorrent::{Info, Metainfo};

fn info(fields: &[(&str, Entry)]) -> Vec<u8> {
    let mut info = Entry::dict();
    info.set("name", "plan");
    info.set("piece length", 16_384);
    info.set("pieces", vec![0_u8; 20]);
    info.set("length", 100);
    for (key, value) in fields {
        info.set(key, value.clone());
    }
    let mut root = Entry::dict();
    root.set("info", info);
    root.encode()
}

fn error(file: &[u8]) -> String {
    Metainfo::read(file).unwrap_err()
}

fn file(length: i64, path: &[&str], attributes: &str) -> Entry {
    let mut file = Entry::dict();
    file.set("length", length);
    file.set("path", Entry::List(path.iter().map(|name| Entry::from(*name)).collect()));
    file.set("attr", attributes);
    file
}

#[test]
fn a_torrent_file_has_files_and_trackers() {
    let sample = Sample::new(&[40_000, 0, 3], 16_384)
        .tracker("http://a.example/announce")
        .tracker("udp://b.example:80")
        .tracker("http://a.example/announce");
    let torrent = Metainfo::read(&sample.file()).unwrap();
    assert_eq!(torrent.trackers, [["http://a.example/announce"], ["udp://b.example:80"]]);
    let info = torrent.info;
    assert_eq!((info.name.as_str(), info.has_folder, info.is_private), ("sample", true, false));
    let sizes: Vec<_> = info.files.iter().map(|file| (file.path.join("/"), file.size)).collect();
    assert_eq!(sizes, [("0.bin".into(), 40_000), ("1.bin".into(), 0), ("2.bin".into(), 3)]);
    assert_eq!((info.layout.count(), info.layout.size()), (3, 40_003));
    assert_eq!(info.raw(), &sample.raw_info());
    assert_eq!(Info::restore(&info.write()).unwrap(), info);
    assert_eq!(Info::read(sample.raw_info()).unwrap(), info);
}

#[test]
fn a_single_file_has_no_folder() {
    let torrent = Metainfo::read(&info(&[("private", 1.into())])).unwrap();
    assert!(!torrent.info.has_folder && torrent.info.is_private);
    assert_eq!(torrent.info.files[0].path, ["plan"]);
}

#[test]
fn padding_and_links_are_not_files() {
    let files = [file(100, &["a"], ""), file(16_284, &[".pad", "1"], "p"), file(0, &["b"], "l")];
    let torrent = Metainfo::read(&info(&[("files", Entry::List(files.to_vec()))])).unwrap();
    let ignored: Vec<_> = torrent.info.files.iter().map(|file| file.is_ignored).collect();
    assert_eq!(ignored, [false, true, true]);
}

#[test]
fn damaged_torrents_are_refused() {
    let damaged = "The torrent is damaged";
    for (fields, expected) in [
        (vec![("length", (-1).into())], damaged),
        (vec![("length", "text".into())], damaged),
        (vec![("length", 0.into()), ("pieces", "".into())], "The torrent is empty"),
        (vec![("length", 16_385.into())], damaged),
        (vec![("length", i64::MAX.into())], "The torrent is too large"),
        (vec![("piece length", 0.into())], damaged),
        (vec![("piece length", (-5).into())], damaged),
        (vec![("piece length", (1_i64 << 30).into())], "The pieces of the torrent are too large"),
        (vec![("pieces", vec![0_u8; 19].into())], damaged),
        (vec![("pieces", vec![0_u8; 40].into())], damaged),
        (vec![("pieces", 5.into())], damaged),
        (vec![("name", "".into())], damaged),
        (vec![("files", Entry::List(vec![file(1, &[], "")]))], damaged),
        (vec![("files", Entry::List(vec![file(-1, &["a"], "")]))], damaged),
        (vec![("files", Entry::List(vec![1.into()]))], damaged),
    ] {
        assert_eq!(error(&info(&fields)), expected, "{fields:?}");
    }
    let many = vec![file(0, &["a"], ""); 50_001];
    assert_eq!(error(&info(&[("files", Entry::List(many))])), "The torrent has too many files");
    for other in [&b""[..], b"<html>", b"le", b"d4:infoi5ee", &vec![b'd'; 100_000]] {
        assert_eq!(error(other), "This is not a torrent file");
    }
}

#[test]
fn a_torrent_of_version_2_has_a_hash_for_each_piece() {
    let (small, large) = (content(20_000, 1), content(150_000, 2));
    let torrent = version_2(&[(&["a", "b"], &small), (&["c"], &large)], 65_536).encode();
    let info = Metainfo::read(&torrent).unwrap().info;
    let paths: Vec<_> = info.files.iter().map(|file| file.path.join("/")).collect();
    assert_eq!(paths, ["a/b", "c"]);
    assert_eq!((info.layout.count(), info.layout.size()), (4, 170_000));
    for (piece, bytes) in [&small[..]].into_iter().chain(large.chunks(65_536)).enumerate() {
        assert!(info.is_correct(piece.try_into().unwrap(), bytes), "{piece}");
        assert!(!info.is_correct(piece.try_into().unwrap(), &bytes[1..]), "{piece}");
    }
    assert_eq!(Info::restore(&info.write()).unwrap(), info);
}

#[test]
fn wrong_hashes_of_version_2_are_refused() {
    let large = content(150_000, 2);
    let torrent = version_2(&[(&["c"], &large)], 65_536);
    let Entry::Dict(mut fields) = torrent else { unreachable!() };
    let good = Entry::Dict(fields.clone()).encode();
    let place = good.windows(12).position(|part| part == b"piece layers").unwrap() + 80;
    let mut changed = good.clone();
    changed[place] ^= 1;
    assert_eq!(error(&changed), "The torrent is damaged");
    fields.remove(&b"piece layers"[..]);
    let missing = "A link to a torrent of version 2 is not supported yet";
    assert_eq!(error(&Entry::Dict(fields).encode()), missing);
}

proptest! {
    #[test]
    fn no_file_is_a_panic(bytes: Vec<u8>) {
        let _ = Metainfo::read(&bytes);
        let _ = Info::read(bytes.into());
    }

    #[test]
    fn a_changed_file_is_not_a_panic(place in 0_usize..1000, byte: u8, is_new: bool) {
        let file = if is_new {
            version_2(&[(&["a", "b"], &vec![1; 20_000]), (&["c"], &vec![2; 70_000])], 16_384).encode()
        } else {
            Sample::new(&[40_000, 0, 3], 16_384).tracker("http://a.example").file()
        };
        let mut file = file;
        let place = place % file.len();
        file[place] = byte;
        if let Ok(torrent) = Metainfo::read(&file) {
            let layout = &torrent.info.layout;
            for piece in 0..layout.count().min(100) {
                layout.parts(piece, 0, layout.piece_size(piece));
            }
        }
    }
}
