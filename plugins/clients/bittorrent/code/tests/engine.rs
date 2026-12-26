//! Clients with real sockets and files on this computer.

#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod local;
mod shared;

use std::cell::RefCell;
use std::fs;
use std::time::Duration;

use local::{Folder, tracker};
use shared::{LOCAL, Sample, quiet};
use tokio::io::AsyncWriteExt as _;
use tokio::net::TcpListener;
use tokio::select;
use tokio::time::{Instant, sleep, timeout};
use wasm_plugin_bittorrent::{Client, Engine, Filter, Net as _, Options, Report, Sockets};

fn engine(sockets: &Sockets) -> Engine {
    Engine::new(Client::new(quiet(), LOCAL, sockets.port(), fastrand::Rng::new()))
}

/// Waits until something is true.
async fn until(is_over: impl Fn() -> bool) {
    let wait = async {
        while !is_over() {
            sleep(Duration::from_millis(20)).await;
        }
    };
    assert!(timeout(Duration::from_mins(2), wait).await.is_ok(), "it takes too long");
}

#[tokio::test]
async fn a_torrent_goes_over_real_connections() {
    let root = tempfile::tempdir().unwrap();
    let (track, url) = tracker().await;
    let sample = Sample::new(&[3_000_000, 10, 5_000_000], 256 * 1024).tracker(&url);
    let (first, second) =
        (Folder::new(&root.path().join("1")), Folder::new(&root.path().join("2")));
    fs::create_dir_all(root.path().join("1/sample")).unwrap();
    for (name, content) in &sample.files {
        fs::write(root.path().join("1/sample").join(name), content).unwrap();
    }
    let sockets = [Sockets::open().await, Sockets::open().await];
    assert!(sockets.iter().all(Sockets::is_open));
    let engines = sockets.each_ref().map(engine);
    let reports = RefCell::new(Vec::new());
    let options = Options { is_paused: true, ..Options::default() };
    engines[0].act(|client, now| {
        let hash = client.add(sample.addition(), options, now).unwrap();
        client.check(hash, now);
        client.resume(hash, now);
    });
    let story = async {
        sleep(Duration::from_millis(500)).await;
        let options = Options::default();
        let hash = engines[1].act(|client, now| client.add(sample.magnet(), options, now)).unwrap();
        until(|| reports.borrow().contains(&Report::Complete(hash))).await;
        engines[1].end();
        sleep(Duration::from_millis(100)).await;
    };
    let start = Instant::now();
    let seed = engines[0].run(&sockets[0], &first, &first, |_| {});
    let other = engines[1].run(&sockets[1], &second, &second, |one| reports.borrow_mut().push(one));
    select! {
        ((), ()) = async { tokio::join!(story, other) } => {}
        () = seed => panic!("the first client has ended"),
        () = track => {}
    }
    assert!(start.elapsed() < Duration::from_secs(60));
    for (name, content) in &sample.files {
        assert_eq!(&fs::read(root.path().join("2/sample").join(name)).unwrap(), content);
    }
    // The next start knows everything.
    let again = engine(&sockets[1]);
    again.restore(&second).await;
    let torrent = again.look(|client| client.torrent(sample.hash()).unwrap().progress());
    assert_eq!(torrent, (8_000_010, 8_000_010));
}

/// Runs a client with a torrent of one tracker until the tracker has a message.
async fn message_of(url: &str) -> String {
    let root = tempfile::tempdir().unwrap();
    let folder = Folder::new(root.path());
    let sockets = Sockets::open().await;
    let engine = engine(&sockets);
    let sample = Sample::new(&[100], 16 * 1024).tracker(url);
    let options = Options::default();
    let hash = engine.act(|client, now| client.add(sample.addition(), options, now)).unwrap();
    let message =
        || engine.look(|client| client.torrent(hash)?.trackers.all().first()?.message.clone());
    select! {
        () = engine.run(&sockets, &folder, &folder, |_| {}) => {}
        () = until(|| message().is_some()) => {}
    }
    message().unwrap()
}

/// Answers the first connection with some bytes, and then keeps it open.
async fn answer(listener: TcpListener, bytes: Vec<u8>, is_endless: bool) {
    let (mut stream, _) = listener.accept().await.unwrap();
    while stream.write_all(&bytes).await.is_ok() && is_endless {}
    std::future::pending::<()>().await;
}

#[tokio::test]
async fn a_tracker_with_bad_answers_is_told() {
    let head = b"HTTP/1.1 200 OK\r\n\r\n";
    let away = b"HTTP/1.1 302 Found\r\nLocation: ftp://example.com/\r\n\r\n";
    let missing = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
    for (bytes, is_endless, expected) in [
        (head.to_vec(), true, "damaged"),
        (vec![b'a'; 5000], true, "damaged"),
        (away.to_vec(), false, "not allowed"),
        (missing.to_vec(), false, "404"),
        (b"HTTP/1.1 503 Busy\r\n\r\n".to_vec(), false, "503"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/announce", listener.local_addr().unwrap());
        let message = select! {
            message = message_of(&url) => message,
            () = answer(listener, bytes, is_endless) => unreachable!(),
        };
        assert!(message.contains(expected), "{message}");
    }
    let message = message_of("http://127.0.0.1:1/announce").await;
    assert_eq!(message, "The connection was refused");
}

#[tokio::test]
async fn a_client_without_local_connections_does_not_ask_this_computer() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://localhost:{}/announce", listener.local_addr().unwrap().port());
    let sockets = Sockets::open().await;
    let engine =
        Engine::new(Client::new(quiet(), Filter::default(), sockets.port(), fastrand::Rng::new()));
    let root = tempfile::tempdir().unwrap();
    let folder = Folder::new(root.path());
    let sample = Sample::new(&[100], 16 * 1024).tracker(&url);
    let options = Options::default();
    let hash = engine.act(|client, now| client.add(sample.addition(), options, now)).unwrap();
    let message =
        || engine.look(|client| client.torrent(hash)?.trackers.all().first()?.message.clone());
    select! {
        () = engine.run(&sockets, &folder, &folder, |_| {}) => {}
        () = until(|| message().is_some()) => {}
        _ = listener.accept() => panic!("the client has connected"),
    }
    assert_eq!(message().unwrap(), "The address of the tracker is not allowed");
}
