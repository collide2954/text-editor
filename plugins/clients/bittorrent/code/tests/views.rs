//! Tests of the lists in a real window. The files are in memory, and the other clients and the tracker
//! are on this computer.
#![expect(clippy::unwrap_used, reason = "a test fails with a panic")]

mod local;
#[path = "../../../../../crates/text-editor-window/tests/session/mod.rs"]
mod session;
mod shared;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::future::pending;
use std::time::Duration;

use local::{Folder, tracker};
use session::{Session, line};
use shared::{LOCAL, Sample, quiet};
use text_editor_interface::{
    Answer, Call, FileId, FolderId, FromPlugin, Opened, OpenedFolder, Outcome, QuestionId,
    StoredFile, ToPlugin, decode,
};
use text_editor_protocol::{Answer as HostAnswer, Call as HostCall};
use text_editor_window::Row;
use tokio::select;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{sleep, timeout};
use wasm_plugin_bittorrent::{Client, Engine, Net as _, Options, Sockets, serve};

/// The file that the user selects.
const SELECTED: FileId = FileId(u32::MAX);
/// The number of files in a folder of the host, for the IDs of the files.
const MOST: usize = 1000;

/// A folder of the plugin in the downloads folder.
#[derive(Default)]
struct Stored {
    name: String,
    files: Vec<(String, Option<Vec<u8>>)>,
    finished: BTreeSet<usize>,
}

/// The files and the saved values of the plugin, in memory.
#[derive(Default)]
struct Host {
    values: BTreeMap<String, Vec<u8>>,
    folders: Vec<Stored>,
    /// The content of the file that the user selects.
    torrent: Vec<u8>,
}

impl Host {
    fn file(&mut self, file: FileId) -> (&mut Stored, usize) {
        let file = file.0 as usize;
        (&mut self.folders[file / MOST], file % MOST)
    }

    /// Returns the content of a file with its path.
    fn content(&self, path: &str) -> Option<&[u8]> {
        self.folders.iter().find_map(|folder| {
            let own = |file: &str| format!("{}/{file}", folder.name);
            let (_, content) = folder.files.iter().find(|(file, _)| own(file) == path)?;
            content.as_deref()
        })
    }

    fn answer(&mut self, call: Call) -> Outcome {
        match call {
            Call::Load { name } => return Outcome::Loaded(self.values.get(&name).cloned()),
            Call::Save { name, content } => _ = self.values.insert(name, content),
            Call::Delete { name } => _ = self.values.remove(&name),
            Call::Read { file, start, length } => {
                let (start, length) = (usize::try_from(start).unwrap(), length as usize);
                let content = if file == SELECTED {
                    &self.torrent
                } else {
                    let (folder, file) = self.file(file);
                    folder.files[file].1.as_ref().unwrap()
                };
                let end = content.len().min(start + length);
                return Outcome::Content(content[start..end].to_vec());
            }
            Call::OpenFolder { name, files, is_known } => {
                let known = self.folders.iter().position(|folder| folder.name == name);
                assert_eq!(known.is_some(), is_known, "{name}");
                let number = known.unwrap_or(self.folders.len());
                if !is_known {
                    let files = files.iter().map(|file| (file.path.join("/"), None)).collect();
                    self.folders.push(Stored { name: name.clone(), files, ..Stored::default() });
                }
                let folder = &self.folders[number];
                let stored = folder.files.iter().enumerate().map(|(index, (_, content))| {
                    let file = FileId(u32::try_from(number * MOST + index).unwrap());
                    let size = content.as_ref().map(|content| content.len() as u64);
                    StoredFile { file, size, is_complete: folder.finished.contains(&index) }
                });
                let files = stored.collect();
                let folder = FolderId(u32::try_from(number).unwrap());
                return Outcome::Folder(OpenedFolder { folder, name, files, free: 1 << 40 });
            }
            Call::Write { file, start, content } => {
                let (folder, file) = self.file(file);
                let own = folder.files[file].1.get_or_insert_default();
                let start = usize::try_from(start).unwrap();
                own.resize(own.len().max(start + content.len()), 0);
                own[start..start + content.len()].copy_from_slice(&content);
            }
            Call::Finish { file, .. } if file != SELECTED => {
                let (folder, file) = self.file(file);
                folder.finished.insert(file);
                return Outcome::Finished { path: folder.files[file].0.clone() };
            }
            Call::DeleteFolder { folder } => {
                self.folders[folder.0 as usize] = Stored::default();
            }
            Call::Finish { .. } | Call::Sync { .. } | Call::CloseFolder { .. } => {}
            call => panic!("{call:?}"),
        }
        Outcome::Done
    }
}

/// An editor with the plugin.
struct Window<'a> {
    /// The editor is large, and each future of a test would contain it.
    session: Box<Session>,
    host: &'a mut Host,
    plugin: UnboundedSender<ToPlugin>,
    messages: UnboundedReceiver<FromPlugin>,
    /// The question for a file, and the path from the user.
    file: Option<(u32, String)>,
    size: (usize, usize),
    /// All messages below the view.
    said: Vec<String>,
}

/// Runs the plugin with a window until the end of a test.
async fn with(host: &mut Host, test: impl AsyncFnOnce(&mut Window<'_>)) {
    let mut session = Box::new(Session::with_plugin(include_str!("../../plugin.toml")));
    let size = (40, 100);
    let effects = session.editor.set_size(size.0, size.1);
    session.take(effects);
    session.calls.clear();
    let (plugin, orders) = unbounded_channel();
    let (editor, messages) = unbounded_channel();
    let said = Vec::new();
    let mut window = Window { session, host, plugin, messages, file: None, size, said };
    let work = async {
        Box::pin(serve(quiet(), orders, editor)).await;
        // The test sees the end at the channel for the messages.
        pending::<()>().await;
    };
    select! {
        () = work => {}
        () = Box::pin(test(&mut window)) => {}
    }
}

impl Window<'_> {
    /// Draws the window, and forwards all messages between it and the plugin until there are no more.
    fn settle(&mut self) -> Vec<Row> {
        loop {
            let rows = self.session.editor.screen(self.size.0, self.size.1).rows;
            let effects = self.session.editor.after_screen();
            self.session.take(effects);
            if !self.forward() {
                return rows;
            }
        }
    }

    /// Does the work of the host. Returns whether there was a message.
    fn forward(&mut self) -> bool {
        let calls = std::mem::take(&mut self.session.calls);
        let mut is_busy = !calls.is_empty();
        for request in calls {
            match request.call {
                HostCall::StartPlugin { zone, width, .. } => {
                    self.session.reply(request.id, Ok(HostAnswer::Done));
                    self.tell(ToPlugin::Attached { zone, width });
                }
                HostCall::ToPlugin { message, .. } => self.tell(decode(&message).unwrap()),
                HostCall::OpenForPlugin { question, path, .. } => {
                    self.file = Some((question, path));
                }
                _ => {}
            }
        }
        while let Ok(message) = self.messages.try_recv() {
            is_busy = true;
            if let FromPlugin::Call { request, call } = message {
                let result = Ok(self.host.answer(call));
                self.tell(ToPlugin::Replied { request, result });
                continue;
            }
            if let FromPlugin::Say(text) = &message {
                self.said.push(text.clone());
            }
            self.session.tell("bittorrent", &message);
        }
        is_busy
    }

    fn tell(&self, message: ToPlugin) {
        // After its end, the plugin gets no more messages.
        let _ = self.plugin.send(message);
    }

    /// Waits until the window shows a text, and returns the lines.
    async fn until(&mut self, text: &str) -> Vec<String> {
        let wait = async {
            loop {
                let lines = self.lines();
                let screen = self.session.editor.screen(self.size.0, self.size.1);
                let mode = screen.mode.to_string();
                if lines.iter().chain([&screen.minibuffer(), &mode]).any(|line| line.contains(text))
                {
                    return lines;
                }
                sleep(Duration::from_millis(5)).await;
            }
        };
        if let Ok(lines) = timeout(Duration::from_secs(20), wait).await {
            return lines;
        }
        let lines = self.lines();
        let bottom = self.session.editor.screen(self.size.0, self.size.1).bottom;
        panic!("{text} is not in {lines:#?} {bottom} {:?}", self.said);
    }

    /// Waits until the plugin has said something.
    async fn heard(&mut self, text: &str) {
        let wait = async {
            while !self.said.iter().any(|said| said == text) {
                self.settle();
                sleep(Duration::from_millis(5)).await;
            }
        };
        let is_over = timeout(Duration::from_secs(20), wait).await.is_ok();
        assert!(is_over, "{text} is not in {:?}", self.said);
    }

    async fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.session.press(key);
            self.settle();
            // The plugin runs while the test waits.
            sleep(Duration::from_millis(5)).await;
            self.settle();
        }
    }

    fn write(&mut self, text: &str) {
        self.session.write(text);
        self.settle();
    }

    fn lines(&mut self) -> Vec<String> {
        self.settle().iter().map(line).collect()
    }

    /// Opens the list, and adds the torrent file of the host.
    async fn add(&mut self) {
        self.press("M-x b i t t o r r e n t RET").await;
        self.until("Address").await;
        self.press("a").await;
        self.until("Others see the IP address of this computer").await;
        self.press("y").await;
        self.until("Torrent file: ").await;
        self.press("t RET").await;
        let (question, _) = self.file.take().unwrap();
        let size = self.host.torrent.len() as u64;
        let answer = Some(Answer::File(Opened { file: SELECTED, name: "a.torrent".into(), size }));
        self.tell(ToPlugin::Answered { question: QuestionId(question), answer });
    }
}

/// Returns the row of the torrent in the list.
fn row(lines: &[String]) -> &str {
    let head = lines.iter().position(|line| line.trim_start().starts_with("Name ")).unwrap();
    &lines[head + 1]
}

/// Runs a test with another client that has all files.
async fn with_seed(
    sample: &Sample,
    track: impl Future<Output = ()>,
    test: impl Future<Output = ()>,
) {
    let root = tempfile::tempdir().unwrap();
    let folder = Folder::new(root.path());
    fs::create_dir_all(root.path().join("sample")).unwrap();
    for (name, content) in &sample.files {
        fs::write(root.path().join("sample").join(name), content).unwrap();
    }
    let sockets = Sockets::open().await;
    let engine = Engine::new(Client::new(quiet(), LOCAL, sockets.port(), fastrand::Rng::new()));
    let options = Options { is_paused: true, ..Options::default() };
    engine.act(|client, now| {
        let hash = client.add(sample.addition(), options, now).unwrap();
        client.check(hash, now);
        client.resume(hash, now);
    });
    select! {
        () = track => {}
        () = Box::pin(engine.run(&sockets, &folder, &folder, |_| {})) => {}
        () = test => {}
    }
}

#[tokio::test]
async fn a_download_starts_only_after_the_user_has_seen_its_files() {
    let (track, url) = tracker().await;
    let sample = Sample::new(&[300_000, 10, 500_000], 32 * 1024).tracker(&url);
    let mut host = Host { torrent: sample.file(), ..Host::default() };
    let test = with(&mut host, async |window| {
        window.press("M-x b i t t o r r e n t RET").await;
        let lines = window.until("There are no torrents.").await;
        assert!(lines[0].starts_with("  a    add a torrent file"), "{lines:#?}");
        assert!(lines.iter().any(|line| line.contains("Upload    0/s, the limit is 500k/s")));
        window.press("q").await;
        window.add().await;
        window.until("Download sample (3 files, 781k) to the downloads folder? (y/n)").await;
        assert_eq!(window.host.folders.len(), 0, "nothing is on the disk before the answer");
        window.press("n").await;
        let lines = window.until("Not started.").await;
        assert!(row(&lines).ends_with("Not started"), "{lines:#?}");

        // The second file stays out.
        window.press("RET").await;
        let lines = window.until("*bittorrent: sample*").await;
        let files = lines.iter().position(|line| line.trim().starts_with("Get")).unwrap();
        assert_eq!(lines[files + 2], format!("  yes     10    0%  {}", sample.files[1].0));
        window.press("n RET").await;
        let lines = window.until("   no     10").await;
        assert!(lines.iter().any(|line| line == "  Size      781k, 0% done"));
        assert!(lines[files + 1].starts_with("  yes   293k    0%"), "{lines:#?}");
        window.press("s").await;
        window.until("Download sample (2 files, 781k) to the downloads folder? (y/n)").await;
        window.press("y").await;
        window.heard("sample is complete").await;
        window.press("q").await;
        let lines = window.until("Seeding").await;
        assert!(row(&lines).contains("100%"), "{lines:#?}");
        window.until("BitTorrent:1").await;
    });
    Box::pin(with_seed(&sample, track, test)).await;
    let of = |name: &str| format!("sample/{name}");
    for index in [0, 2] {
        let (name, content) = &sample.files[index];
        assert_eq!(host.content(&of(name)), Some(&content[..]));
    }
    let folder = &host.folders[0];
    assert!(!folder.finished.contains(&1));
}

#[tokio::test]
async fn a_magnet_link_shows_its_size_before_the_download() {
    let (track, url) = tracker().await;
    let sample = Sample::new(&[100_000], 32 * 1024).tracker(&url);
    let link = format!("magnet:?xt=urn:btih:{}&tr={url}", sample.hash());
    let mut host = Host::default();
    let test = with(&mut host, async |window| {
        window.press("M-x b i t t o r r e n t RET").await;
        window.press("m").await;
        window.until("Others see the IP address of this computer").await;
        window.press("y").await;
        window.until("Magnet link: ").await;
        window.write("magnet:?nothing");
        window.press("RET").await;
        window.heard("The link does not name a torrent").await;
        window.press("m").await;
        window.until("Magnet link: ").await;
        window.write(&link);
        window.press("RET").await;
        window.until("Download sample (1 file, 98k) to the downloads folder? (y/n)").await;
        assert_eq!(window.host.folders.len(), 0);
        window.press("y").await;
        window.heard("sample is complete").await;
    });
    Box::pin(with_seed(&sample, track, test)).await;
    assert_eq!(host.folders.len(), 1);
}

#[tokio::test]
async fn the_files_stay_unless_the_user_deletes_them() {
    let (track, url) = tracker().await;
    let sample = Sample::new(&[100_000], 32 * 1024).tracker(&url);
    let mut host = Host { torrent: sample.file(), ..Host::default() };
    let test = async {
        for (keys, question, are_there) in [
            ("d", "Remove sample from the list? The files stay. (y/n)", true),
            ("D", "Remove sample and delete its downloaded files (98k)? (y/n)", false),
        ] {
            host.folders.clear();
            with(&mut host, async |window| {
                window.press("M-x b i t t o r r e n t RET").await;
                if window.host.values.contains_key("settings") {
                    window.press("a").await;
                    window.until("Torrent file: ").await;
                    window.press("t RET").await;
                    let (question, _) = window.file.take().unwrap();
                    let size = window.host.torrent.len() as u64;
                    let file = Opened { file: SELECTED, name: "a.torrent".into(), size };
                    let answer = Some(Answer::File(file));
                    window.tell(ToPlugin::Answered { question: QuestionId(question), answer });
                } else {
                    window.press("q").await;
                    window.add().await;
                }
                window.until("Download sample").await;
                window.press("y").await;
                window.heard("sample is complete").await;
                window.press(keys).await;
                window.until(question).await;
                window.press("n").await;
                window.press(keys).await;
                window.press("y").await;
                window.until("There are no torrents.").await;
                let hash = sample.hash().to_string();
                let is_gone = async {
                    while window.host.values.keys().any(|name| name.contains(&hash)) {
                        window.settle();
                        sleep(Duration::from_millis(5)).await;
                    }
                };
                assert!(timeout(Duration::from_secs(20), is_gone).await.is_ok());
            })
            .await;
            assert_eq!(host.folders[0].files.len(), usize::from(are_there));
        }
    };
    Box::pin(with_seed(&sample, track, test)).await;
}

#[tokio::test]
async fn the_limits_stay_after_a_restart() {
    let mut host = Host::default();
    with(&mut host, async |window| {
        window.press("M-x b i t t o r r e n t RET").await;
        window.press("l").await;
        window.until("Download limit in kB/s, or nothing for no limit: ").await;
        window.press("a RET").await;
        window.heard("a is not a number for a limit").await;
        window.press("l 2 0 0 RET").await;
        window.until("Download  0/s, the limit is 200k/s").await;
        window.press("u").await;
        window.until("no limit: 500").await;
        window.press("DEL DEL DEL RET").await;
        window.until("Upload    0/s, without a limit").await;
        window.press("r DEL DEL DEL DEL 1 . 5 RET").await;
        window.until("A complete torrent stops at 1.50").await;
    })
    .await;
    with(&mut host, async |window| {
        window.press("M-x b i t t o r r e n t RET").await;
        window.until("Download  0/s, the limit is 200k/s").await;
        window.until("Upload    0/s, without a limit").await;
        window.until("A complete torrent stops at 1.50").await;
    })
    .await;
}

#[tokio::test]
async fn a_download_continues_without_a_window_and_after_a_restart() {
    let (track, url) = tracker().await;
    let sample = Sample::new(&[600_000], 32 * 1024).tracker(&url);
    let mut host = Host { torrent: sample.file(), ..Host::default() };
    let test = async {
        with(&mut host, async |window| {
            window.add().await;
            window.until("Download sample").await;
            window.press("y").await;
            window.until("BitTorrent:1").await;
            window.tell(ToPlugin::Detached);
            while !window.host.folders.iter().any(|folder| folder.finished.contains(&0)) {
                window.forward();
                sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(window.said, [""; 0], "without a window, nothing is lost");
            sleep(Duration::from_millis(100)).await;
            window.tell(ToPlugin::Attached { zone: "UTC".into(), width: 100 });
            window.heard("sample is complete").await;
        })
        .await;
        with(&mut host, async |window| {
            window.press("M-x b i t t o r r e n t RET").await;
            let lines = window.until("Seeding").await;
            assert!(row(&lines).contains("100%"), "{lines:#?}");
            window.press("Q").await;
            window.until("Stop all torrents until the next start? (y/n)").await;
            window.press("y").await;
            let is_over = async {
                while !window.messages.is_closed() {
                    window.settle();
                    sleep(Duration::from_millis(5)).await;
                }
            };
            assert!(timeout(Duration::from_secs(20), is_over).await.is_ok());
        })
        .await;
    };
    Box::pin(with_seed(&sample, track, test)).await;
    assert_eq!(
        host.content(&format!("sample/{}", sample.files[0].0)),
        Some(&sample.files[0].1[..])
    );
}
