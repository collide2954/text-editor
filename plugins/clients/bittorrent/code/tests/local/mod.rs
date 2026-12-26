//! The files and the saved values of a client on the real disk, and a tracker on this computer.

#![allow(dead_code, reason = "each test program uses its own part")]
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]
#![expect(clippy::unused_async_trait_impl, reason = "the files of a test need no waiting")]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use bytes::Bytes;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use wasm_plugin_bittorrent::{Disk, InfoHash, Keep, Opened, Part, Place};

/// The files of a client in a folder.
#[derive(Debug)]
pub struct Folder {
    root: PathBuf,
    open: RefCell<BTreeMap<InfoHash, Vec<PathBuf>>>,
    values: RefCell<BTreeMap<String, Bytes>>,
}

impl Folder {
    pub fn new(root: &Path) -> Self {
        fs::create_dir_all(root).unwrap();
        Self { root: root.to_owned(), open: RefCell::default(), values: RefCell::default() }
    }

    fn path(&self, hash: InfoHash, part: Part) -> PathBuf {
        self.open.borrow()[&hash][part.file.unwrap()].clone()
    }
}

#[expect(clippy::needless_pass_by_value, reason = "`map_err` gives the value away")]
fn text(error: std::io::Error) -> String {
    error.to_string()
}

impl Disk for Folder {
    async fn open(&self, hash: InfoHash, place: Place) -> Result<Opened, String> {
        let name = place.known.unwrap_or(place.name);
        let folder = self.root.join(&name);
        let paths: Vec<PathBuf> =
            place
                .files
                .iter()
                .map(|file| {
                    if place.has_folder { folder.join(file.path.join("/")) } else { folder.clone() }
                })
                .collect();
        let sizes = paths.iter().map(|path| fs::metadata(path).ok().map(|data| data.len()));
        let sizes = sizes.collect();
        self.open.borrow_mut().insert(hash, paths);
        Ok(Opened { name, sizes, finished: BTreeSet::new(), free: u64::MAX })
    }

    async fn read(&self, hash: InfoHash, part: Part) -> Result<Bytes, String> {
        let mut file = File::open(self.path(hash, part)).map_err(text)?;
        file.seek(SeekFrom::Start(part.start)).map_err(text)?;
        let mut content = vec![0; part.length as usize];
        file.read_exact(&mut content).map_err(text)?;
        Ok(content.into())
    }

    async fn write(&self, hash: InfoHash, part: Part, content: Bytes) -> Result<(), String> {
        let path = self.path(hash, part);
        fs::create_dir_all(path.parent().unwrap()).map_err(text)?;
        let mut file = OpenOptions::new().create(true).truncate(false).write(true).open(path);
        let file = file.as_mut().map_err(|error| error.to_string())?;
        file.seek(SeekFrom::Start(part.start)).map_err(text)?;
        file.write_all(&content).map_err(text)
    }

    async fn finish(&self, hash: InfoHash, file: usize) -> Result<(), String> {
        let path = self.open.borrow()[&hash][file].clone();
        OpenOptions::new().create(true).append(true).open(path).map_err(text).map(drop)
    }

    async fn sync(&self, _: InfoHash) -> Result<(), String> {
        Ok(())
    }

    async fn leave(&self, hash: InfoHash) {
        self.open.borrow_mut().remove(&hash);
    }

    async fn delete(&self, _: InfoHash, place: Place) -> Result<(), String> {
        fs::remove_dir_all(self.root.join(place.known.unwrap())).map_err(text)
    }
}

impl Keep for Folder {
    async fn load(&self, name: &str) -> Option<Vec<u8>> {
        self.values.borrow().get(name).map(|value| value.to_vec())
    }

    async fn save(&self, name: &str, value: Bytes) -> Result<(), String> {
        self.values.borrow_mut().insert(name.to_owned(), value);
        Ok(())
    }

    async fn erase(&self, name: &str) {
        self.values.borrow_mut().remove(name);
    }
}

/// Answers each announcement with all other ports that it knows.
pub async fn track(listener: TcpListener) {
    let mut ports = BTreeSet::new();
    loop {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") && stream.read_buf(&mut request).await.unwrap() > 0 {}
        let request = String::from_utf8(request).unwrap();
        let port = request.split("&port=").nth(1).and_then(|rest| rest.split('&').next());
        let port: u16 = port.unwrap().parse().unwrap();
        ports.insert(port);
        let mut body = b"d8:intervali60e5:peers".to_vec();
        let others = ports.iter().filter(|other| **other != port);
        let peers: Vec<u8> =
            others.flat_map(|port| [&[127, 0, 0, 1][..], &port.to_be_bytes()].concat()).collect();
        write!(body, "{}:", peers.len()).unwrap();
        body.extend(peers);
        body.push(b'e');
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
        stream.write_all(&[head.as_bytes(), &body].concat()).await.unwrap();
    }
}

/// Starts a tracker, and returns its address.
pub async fn tracker() -> (impl Future<Output = ()>, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address: SocketAddr = listener.local_addr().unwrap();
    (track(listener), format!("http://{address}/announce"))
}
