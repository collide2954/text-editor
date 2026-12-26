//! A torrent of the user, with its state, files and trackers.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::time::Duration;

use bytes::Bytes;
use text_editor_interface::text::short;

use crate::announce::Trackers;
use crate::bits::Bits;
use crate::hash::{Hasher, InfoHash};
use crate::layout::Part;
use crate::limit::Rate;
use crate::metainfo::Info;
use crate::peer::{Contacts, Peers, Source, Stage};
use crate::picker::{Key, Picker};
use crate::saved::Saved;
use crate::shared::{Action, Job, Opened, Place, Report, Shared};
use crate::tracker::{Announcement, Answer, Moment};
use crate::wire::{Message, PeerId};

/// The size of a part of a file that the client reads for a check.
const CHECK: u32 = 1024 * 1024;
/// The time between two versions of the saved progress.
const SAVE: Duration = Duration::from_secs(30);
/// The time between two lookups in the hash table, with and without peers.
const LOOKUP: Duration = Duration::from_mins(15);
const SHORT_LOOKUP: Duration = Duration::from_mins(1);
/// The number of connections that can wait for an answer at the same time.
const MOST_OPENING: usize = 30;
/// The number of peers in a request to a tracker.
const WANTED: u32 = 50;

/// The error of a complete torrent without its files.
const GONE: &str = "The files are not in the downloads folder. A check downloads them again";

/// The start of the ID of this client.
const OWN: &[u8; 8] = b"-tE1000-";

/// The state of a torrent.
#[derive(Debug)]
pub enum Phase {
    /// The user has stopped the torrent, or it has reached the ratio.
    Paused,
    /// The files are not open yet.
    Opening,
    Checking(Check),
    Running,
    Failed(String),
}

/// A check of the files on the disk.
#[derive(Debug)]
pub struct Check {
    piece: u32,
    begin: u32,
    hasher: Option<Hasher>,
    have: Bits,
}

#[derive(Debug)]
#[expect(clippy::struct_excessive_bools, reason = "each one is a fact of its own")]
pub struct Torrent {
    pub hash: InfoHash,
    /// The content, which arrives from peers for a magnet link.
    pub info: Option<Info>,
    name: String,
    pub phase: Phase,
    /// The name of the file or the folder on the disk.
    place: Option<String>,
    /// The size of each file on the disk at the start.
    sizes: Vec<Option<u64>>,
    /// The files with their final names.
    finished: BTreeSet<usize>,
    /// The space on the disk at the start, in bytes.
    free: u64,
    /// Whether the files are open.
    has_files: bool,
    /// Whether the client compares all files with the torrent after it has opened them.
    needs_check: bool,
    /// Whether the torrent is paused again after its check.
    only_checks: bool,
    /// The addresses of the trackers as they were in the torrent.
    groups: Vec<Vec<String>>,
    pub trackers: Trackers,
    /// The number of the last announcement to each tracker.
    announced: BTreeMap<usize, u64>,
    pub picker: Option<Picker>,
    /// The files that the user does not want.
    pub skipped: BTreeSet<usize>,
    pub contacts: Contacts,
    pub peers: Peers,
    pub own: PeerId,
    key: u32,
    pub uploaded: u64,
    pub downloaded: u64,
    pub wasted: u64,
    pub down: Rate,
    pub up: Rate,
    /// Whether all wanted files were complete at the last look.
    was_complete: bool,
    /// Whether the user continues a torrent beyond the ratio.
    ignores_ratio: bool,
    /// Whether the torrent stops as soon as its content is known.
    pub waits: bool,
    /// The reason why the content of a magnet link does not arrive.
    pub obstacle: Option<String>,
    pub next_choice: Duration,
    pub next_chance: Duration,
    /// The peer that gets a chance without giving anything.
    pub chance: Option<Key>,
    next_lookup: Duration,
    lookups: u32,
    saved: Duration,
    /// Whether there is something new to save.
    pub is_changed: bool,
}

/// The choices of the user for a new torrent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub is_paused: bool,
    /// Whether the client stops as soon as it has the content of a magnet link, so that the user can
    /// decide about the download.
    pub waits: bool,
    pub skipped: BTreeSet<usize>,
}

impl Torrent {
    pub fn new(
        hash: InfoHash,
        info: Option<Info>,
        name: Option<String>,
        groups: Vec<Vec<String>>,
        options: Options,
        shared: &mut Shared,
    ) -> Self {
        let trackers = Trackers::new(&groups, &mut shared.random);
        let mut torrent = Self {
            hash,
            info: None,
            name: name.unwrap_or_else(|| hash.to_string()),
            phase: Phase::Paused,
            place: None,
            sizes: Vec::new(),
            finished: BTreeSet::new(),
            free: 0,
            has_files: false,
            needs_check: false,
            only_checks: false,
            waits: options.waits,
            groups,
            trackers,
            announced: BTreeMap::new(),
            picker: None,
            skipped: options.skipped,
            contacts: Contacts::default(),
            peers: BTreeMap::new(),
            own: [0; 20],
            key: shared.random.u32(..),
            uploaded: 0,
            downloaded: 0,
            wasted: 0,
            down: Rate::default(),
            up: Rate::default(),
            was_complete: false,
            ignores_ratio: false,
            obstacle: None,
            next_choice: Duration::ZERO,
            next_chance: Duration::ZERO,
            chance: None,
            next_lookup: Duration::ZERO,
            lookups: 0,
            saved: shared.now,
            is_changed: true,
        };
        if let Some(info) = info {
            torrent.describe(info, shared);
        }
        torrent
    }

    /// Creates a torrent from an earlier start.
    pub fn restore(saved: Saved, info: Option<Info>, shared: &mut Shared) -> Self {
        let options = Options { is_paused: true, waits: saved.waits, skipped: saved.skipped };
        let (hash, name) = (saved.hash, saved.name);
        let mut torrent = Self::new(hash, info, name, saved.trackers, options, shared);
        torrent.place = saved.place;
        torrent.needs_check = saved.needs_check;
        (torrent.uploaded, torrent.downloaded) = (saved.uploaded, saved.downloaded);
        torrent.was_complete = saved.is_complete;
        torrent.ignores_ratio = saved.ignores_ratio;
        if let Some(picker) = &mut torrent.picker {
            let read = |bits: &[u8]| Bits::read(bits, picker.have().count());
            match (read(&saved.have), read(&saved.partial)) {
                (Some(have), Some(partial)) => picker.set_have(have, partial),
                _ => torrent.needs_check = true,
            }
        }
        torrent.is_changed = false;
        torrent
    }

    /// Returns the values that a later start needs.
    pub fn to_saved(&self) -> Saved {
        let bits = |bits: fn(&Picker) -> &Bits| {
            self.picker.as_ref().map_or_default(|picker| bits(picker).bytes().to_vec())
        };
        Saved {
            hash: self.hash,
            name: Some(self.name.clone()),
            place: self.place.clone(),
            trackers: self.groups.clone(),
            have: bits(Picker::have),
            partial: bits(Picker::partial),
            skipped: self.skipped.clone(),
            uploaded: self.uploaded,
            downloaded: self.downloaded,
            is_paused: self.only_checks || matches!(self.phase, Phase::Paused),
            is_complete: self.was_complete,
            needs_check: self.needs_check || matches!(self.phase, Phase::Checking(_)),
            ignores_ratio: self.ignores_ratio,
            waits: self.waits,
        }
    }

    pub fn save(&mut self, shared: &mut Shared) {
        (self.saved, self.is_changed) = (shared.now, false);
        shared.act(Action::Save {
            name: self.hash.to_string(),
            value: self.to_saved().write().into(),
            after: self.place.is_some().then_some(self.hash),
        });
    }

    pub fn name(&self) -> &str {
        self.info.as_ref().map_or(&self.name, |info| &info.name)
    }

    pub fn place(&self) -> Option<&str> {
        self.place.as_deref()
    }

    pub fn is_private(&self) -> bool {
        self.info.as_ref().is_some_and(|info| info.is_private)
    }

    /// Whether all wanted files are here.
    pub fn is_complete(&self) -> bool {
        self.picker.as_ref().is_some_and(Picker::is_complete)
    }

    /// Returns the number of bytes in the wanted pieces, and how many of them are here.
    pub fn progress(&self) -> (u64, u64) {
        let (Some(info), Some(picker)) = (&self.info, &self.picker) else { return (0, 0) };
        let (mut size, mut done) = (0, 0);
        for piece in 0..info.layout.count() {
            let is_here = picker.have().has(piece);
            if picker.wants(piece) || is_here {
                let bytes = u64::from(info.layout.piece_size(piece));
                size += bytes;
                done += if is_here { bytes } else { 0 };
            }
        }
        (size, done + picker.active().map(|(_, bytes)| bytes).sum::<u64>())
    }

    /// Returns the size of the files that the user wants, and how much of it is here. The pieces at
    /// the edges of a file can contain a part of another one, which does not count.
    pub fn selection(&self) -> (u64, u64) {
        let Some(info) = &self.info else { return (0, 0) };
        let files = info.files.iter().enumerate();
        let wanted = files.filter(|(file, own)| !own.is_ignored && !self.skipped.contains(file));
        wanted.fold((0, 0), |(size, done), (file, own)| {
            (size + own.size, done + self.progress_of(file))
        })
    }

    /// Returns how many bytes of a file are in complete pieces.
    pub fn progress_of(&self, file: usize) -> u64 {
        let (Some(info), Some(picker)) = (&self.info, &self.picker) else { return 0 };
        let layout = &info.layout;
        let Some(extent) = layout.files().get(file) else { return 0 };
        let pieces = layout.pieces(file);
        let here = pieces.clone().filter(|piece| picker.have().has(*piece)).count();
        if here == pieces.len() {
            return extent.size;
        }
        let length = u64::from(layout.piece_length());
        let end = extent.start + extent.size;
        let bytes = pieces.filter(|piece| picker.have().has(*piece)).map(|piece| {
            let start = u64::from(piece) * length;
            end.min(start + length) - extent.start.max(start)
        });
        bytes.sum()
    }

    /// Notes the content of the torrent.
    pub fn describe(&mut self, info: Info, shared: &mut Shared) {
        let mut picker = Picker::new(info.layout.count(), shared.budget.clone());
        self.skipped.retain(|file| *file < info.files.len());
        picker.set_wanted(wanted(&info, &self.skipped));
        self.picker = Some(picker);
        self.info = Some(info);
        self.is_changed = true;
    }

    /// Keeps the content of the torrent, which never changes.
    pub fn save_info(&self, shared: &mut Shared) {
        if let Some(info) = &self.info {
            let (name, value) = (format!("{}.torrent", self.hash), info.write().into());
            shared.act(Action::Save { name, value, after: None });
        }
    }

    /// Selects the files that the user wants.
    pub fn select(&mut self, skipped: BTreeSet<usize>, shared: &mut Shared) {
        let (Some(info), Some(picker)) = (&self.info, &mut self.picker) else { return };
        let is_new = |file: &usize| !skipped.contains(file);
        // A piece at the edge of a file that was not selected has a part that is not on the disk.
        for file in self.skipped.iter().copied().filter(is_new) {
            for piece in info.layout.pieces(file) {
                if picker.partial().has(piece) {
                    picker.lose(piece);
                }
            }
        }
        self.skipped = skipped;
        picker.set_wanted(wanted(info, &self.skipped));
        self.was_complete &= picker.is_complete();
        self.is_changed = true;
        self.saved = Duration::ZERO;
        if matches!(self.phase, Phase::Running) {
            self.finish_files(None, shared);
        }
        self.refresh(shared);
    }

    /// Moves the files of a piece, or all files, to their final names if they are complete.
    fn finish_files(&mut self, piece: Option<u32>, shared: &mut Shared) {
        let (Some(info), Some(picker)) = (&self.info, &self.picker) else { return };
        let files: Vec<_> = match piece {
            Some(piece) => {
                let parts = info.layout.parts(piece, 0, info.layout.piece_size(piece));
                parts.into_iter().filter_map(|part| part.file).collect()
            }
            None => (0..info.files.len()).collect(),
        };
        for file in files {
            let is_wanted = !self.skipped.contains(&file) && !info.files[file].is_ignored;
            let is_whole = || info.layout.pieces(file).all(|piece| picker.have().has(piece));
            if is_wanted && is_whole() && self.finished.insert(file) {
                shared.act(Action::Finish { hash: self.hash, file });
            }
        }
    }

    pub fn start(&mut self, ignores_ratio: bool, shared: &mut Shared) {
        self.only_checks = false;
        if self.is_running() {
            return;
        }
        self.ignores_ratio |= ignores_ratio;
        self.own[..OWN.len()].copy_from_slice(OWN);
        self.own[OWN.len()..].fill_with(|| shared.random.alphanumeric().try_into().unwrap_or(b'0'));
        self.contacts.reset();
        (self.next_lookup, self.lookups) = (shared.now, 0);
        self.open(shared);
        self.save(shared);
    }

    /// Opens the files, if they are known.
    pub fn open(&mut self, shared: &mut Shared) {
        let Some(info) = &self.info else {
            self.phase = Phase::Running;
            return;
        };
        self.phase = Phase::Opening;
        self.has_files = true;
        let place = self.describe_place(info);
        shared.act(Action::Open { hash: self.hash, place });
    }

    fn describe_place(&self, info: &Info) -> Place {
        Place {
            name: info.name.clone(),
            has_folder: info.has_folder,
            files: info.files.clone(),
            known: self.place.clone(),
        }
    }

    /// Returns the place of the files, if the client has created one.
    pub fn place_on_disk(&self) -> Option<Place> {
        let info = self.info.as_ref().filter(|_| self.place.is_some())?;
        Some(self.describe_place(info))
    }

    pub const fn is_running(&self) -> bool {
        !matches!(self.phase, Phase::Paused | Phase::Failed(_))
    }

    /// Stops the torrent until the user continues it, also one with an error.
    pub fn pause(&mut self, shared: &mut Shared) {
        self.stop(Phase::Paused, shared);
        if matches!(self.phase, Phase::Failed(_)) {
            self.phase = Phase::Paused;
            self.save(shared);
        }
    }

    /// Stops the torrent until the next start of the client.
    pub fn end(&mut self, shared: &mut Shared) {
        let was_running = self.is_running() && !self.only_checks;
        self.stop(Phase::Paused, shared);
        if was_running {
            let value = Saved { is_paused: false, ..self.to_saved() }.write().into();
            let after = self.place.is_some().then_some(self.hash);
            shared.act(Action::Save { name: self.hash.to_string(), value, after });
        }
    }

    /// Opens the files again and compares them with the torrent. A paused one is paused again after
    /// that.
    pub fn recheck(&mut self, shared: &mut Shared) {
        let only_checks = self.only_checks || matches!(self.phase, Phase::Paused);
        self.stop(Phase::Paused, shared);
        self.needs_check = true;
        self.start(false, shared);
        self.only_checks = only_checks;
    }

    /// Ends all connections and closes the files.
    pub fn stop(&mut self, phase: Phase, shared: &mut Shared) {
        for key in self.peers.keys().copied().collect::<Vec<_>>() {
            self.drop_peer(key, true, shared);
        }
        for tracker in self.trackers.stop() {
            self.announce(tracker, Moment::Stopped, shared);
        }
        if let Some(picker) = &mut self.picker {
            picker.clear();
        }
        shared.cache.forget(self.hash);
        self.needs_check |= matches!(self.phase, Phase::Checking(_));
        self.only_checks = false;
        if self.is_running() {
            self.phase = phase;
            self.save(shared);
        }
        if std::mem::take(&mut self.has_files) {
            shared.act(Action::Leave { hash: self.hash });
        }
    }

    pub fn fail(&mut self, message: String, shared: &mut Shared) {
        shared.report(Report::Failed(self.hash, message.clone()));
        self.stop(Phase::Failed(message), shared);
    }

    pub fn opened(&mut self, result: Result<Opened, String>, shared: &mut Shared) {
        let Phase::Opening = self.phase else { return };
        let opened = match result {
            Ok(opened) => opened,
            Err(message) => return self.fail(message, shared),
        };
        let (Some(info), Some(picker)) = (&self.info, &mut self.picker) else { return };
        let is_new = self.place.replace(opened.name).is_none();
        self.sizes = opened.sizes;
        self.finished = opened.finished;
        self.free = opened.free;
        let mut files = info.files.iter().zip(&self.sizes).enumerate();
        let is_gone = files.any(|(index, (file, size))| {
            let is_wanted = !file.is_ignored && !self.skipped.contains(&index);
            is_wanted && file.size > 0 && size.is_none()
        });
        if self.was_complete && !self.needs_check && is_gone {
            // The user has moved the files, and does not expect another download.
            return self.fail(GONE.into(), shared);
        }
        let mut partial = picker.partial().clone();
        let mut have = picker.have().clone();
        for piece in picker.have().iter() {
            for part in info.layout.parts(piece, 0, info.layout.piece_size(piece)) {
                if !is_there(&self.sizes, part) {
                    if part.file.is_some_and(|file| self.skipped.contains(&file)) {
                        partial.insert(piece);
                    } else {
                        have.remove(piece);
                    }
                }
            }
        }
        for piece in partial.iter().filter(|piece| !have.has(*piece)).collect::<Vec<_>>() {
            partial.remove(piece);
        }
        picker.set_have(have, partial);
        if self.needs_check {
            self.check(shared);
        } else {
            self.run(shared);
        }
        if is_new {
            // The next start has to find the files, also after a crash.
            self.save(shared);
        }
    }

    /// Compares all files with the torrent.
    fn check(&mut self, shared: &mut Shared) {
        let Some(count) = self.info.as_ref().map(|info| info.layout.count()) else { return };
        for key in self.peers.keys().copied().collect::<Vec<_>>() {
            self.drop_peer(key, true, shared);
        }
        let have = Bits::new(count);
        self.phase = Phase::Checking(Check { piece: 0, begin: 0, hasher: None, have });
        self.check_next(shared);
    }

    /// Returns how many pieces are checked.
    pub const fn checked(&self) -> Option<u32> {
        if let Phase::Checking(check) = &self.phase { Some(check.piece) } else { None }
    }

    /// Reads the next part for the check, or ends it.
    fn check_next(&mut self, shared: &mut Shared) {
        let (Phase::Checking(check), Some(info)) = (&mut self.phase, &self.info) else { return };
        let layout = &info.layout;
        while check.piece < layout.count() {
            let size = layout.piece_size(check.piece);
            let mut parts = layout.parts(check.piece, 0, size).into_iter();
            if check.begin == 0 && !parts.all(|part| is_there(&self.sizes, part)) {
                check.piece += 1;
                continue;
            }
            let length = CHECK.min(size - check.begin);
            shared.act(Action::Read {
                hash: self.hash,
                piece: check.piece,
                begin: check.begin,
                parts: layout.parts(check.piece, check.begin, length),
            });
            return;
        }
        let have = std::mem::replace(&mut check.have, Bits::new(0));
        if let Some(picker) = &mut self.picker {
            let count = have.count();
            picker.set_have(have, Bits::new(count));
        }
        self.needs_check = false;
        // The files were here already, so this is not the end of a download.
        self.was_complete = self.is_complete();
        if self.only_checks {
            self.phase = Phase::Running;
            self.stop(Phase::Paused, shared);
        } else {
            self.run(shared);
            self.save(shared);
        }
    }

    /// Uses a part of a file that the client has read.
    pub fn read(
        &mut self,
        piece: u32,
        begin: u32,
        result: Result<Bytes, String>,
        shared: &mut Shared,
    ) {
        let Phase::Checking(check) = &mut self.phase else {
            if matches!(self.phase, Phase::Running) {
                match result {
                    Ok(content) => shared.cache.add(self.hash, piece, begin, content),
                    Err(message) => return self.fail(message, shared),
                }
                self.serve_all(shared);
            }
            return;
        };
        let Some(info) = &self.info else { return };
        if (piece, begin) != (check.piece, check.begin) {
            return;
        }
        let (size, wanted) = (info.layout.piece_size(piece), info.piece_hash(piece));
        let hasher = wanted.map(|wanted| (wanted, check.hasher.take()));
        if let (Ok(content), Some((wanted, hasher))) = (result, hasher) {
            let mut hasher = hasher.unwrap_or_else(|| Hasher::new(wanted));
            hasher.update(&content);
            check.begin += u32::try_from(content.len()).unwrap_or(size);
            if check.begin < size && !content.is_empty() {
                check.hasher = Some(hasher);
                return self.check_next(shared);
            }
            if hasher.is(wanted) {
                check.have.insert(piece);
            }
        }
        (check.piece, check.begin) = (piece + 1, 0);
        self.check_next(shared);
    }

    fn run(&mut self, shared: &mut Shared) {
        let (size, done) = self.progress();
        if size - done > self.free {
            let (missing, free) = (short(size - done), short(self.free));
            let message = format!("The disk has only {free} for the missing {missing}");
            return self.fail(message, shared);
        }
        self.phase = Phase::Running;
        self.was_complete &= self.is_complete();
        self.finish_files(None, shared);
        for key in self.peers.keys().copied().collect::<Vec<_>>() {
            self.introduce(key, shared);
        }
        self.tick(shared);
    }

    /// Writes a complete piece.
    pub fn write(&mut self, piece: u32, content: &Bytes, shared: &mut Shared) {
        let Some(info) = &self.info else { return };
        let mut position = 0;
        let mut parts = Vec::new();
        for part in info.layout.parts(piece, 0, info.layout.piece_size(piece)) {
            let end = position + part.length as usize;
            if part.file.is_some_and(|file| !self.skipped.contains(&file)) {
                parts.push((part, content.slice(position..end)));
            }
            position = end;
        }
        shared.act(Action::Write { hash: self.hash, piece, parts });
    }

    pub fn written(&mut self, piece: u32, result: Result<(), String>, shared: &mut Shared) {
        let (Some(info), Some(picker)) = (&self.info, &mut self.picker) else { return };
        picker.end_write(piece);
        if !matches!(self.phase, Phase::Running | Phase::Paused) {
            return;
        }
        if let Err(message) = result {
            return self.fail(message, shared);
        }
        let mut parts = info.layout.parts(piece, 0, info.layout.piece_size(piece)).into_iter();
        let is_skipped = |part: Part| part.file.is_some_and(|file| self.skipped.contains(&file));
        picker.finish(piece, parts.any(is_skipped));
        self.is_changed = true;
        self.finish_files(Some(piece), shared);
        if matches!(self.phase, Phase::Paused) {
            return self.save(shared);
        }
        if self.picker.as_ref().is_some_and(|picker| picker.offers(piece)) {
            for (key, peer) in &mut self.peers {
                let lacks = peer.bits.as_ref().is_some_and(|bits| !bits.has(piece));
                if peer.stage == Stage::Ready && lacks {
                    shared.send(*key, peer, &Message::Have(piece));
                }
            }
        }
        self.refresh(shared);
    }

    /// Updates the interest in each peer, after a piece or a selection.
    fn refresh(&mut self, shared: &mut Shared) {
        for key in self.peers.keys().copied().collect::<Vec<_>>() {
            self.look(key, shared);
        }
        if !self.was_complete && matches!(self.phase, Phase::Running) && self.is_complete() {
            self.was_complete = true;
            self.trackers.complete(shared.now);
            self.save(shared);
            shared.report(Report::Complete(self.hash));
            self.tick(shared);
        }
    }

    /// Returns what the trackers learn.
    fn announcement(&self, moment: Moment, shared: &Shared) -> Announcement {
        let (size, done) = self.progress();
        // The client needs a part of the torrent as long as it does not know its size.
        let left = if self.info.is_some() { size - done.min(size) } else { u64::from(CHECK) };
        let wanted = if moment == Moment::Stopped { 0 } else { WANTED };
        let (hash, id, port, key) = (self.hash, self.own, shared.port, self.key);
        let (uploaded, downloaded) = (self.uploaded, self.downloaded);
        Announcement { hash, id, port, uploaded, downloaded, left, moment, wanted, key }
    }

    fn announce(&mut self, number: usize, moment: Moment, shared: &mut Shared) {
        let job = shared.number();
        self.announced.insert(number, job);
        let Some(tracker) = self.trackers.get(number) else { return };
        let announcement = self.announcement(moment, shared);
        shared.jobs.insert(job, Job::Announce { hash: self.hash, tracker: number });
        if tracker.url.scheme() == "udp" {
            shared.exchanges.insert(job, (tracker.url.clone(), announcement));
            let host = tracker.url.host_str().unwrap_or_default();
            let host = host.trim_matches(['[', ']']).to_owned();
            let port = tracker.url.port().unwrap_or_default();
            shared.act(Action::Resolve { job, host, port });
        } else {
            shared.act(Action::Fetch { job, url: announcement.url(&tracker.url, tracker.id()) });
        }
    }

    pub fn answer(
        &mut self,
        tracker: usize,
        job: u64,
        answer: Result<Answer, String>,
        shared: &mut Shared,
    ) {
        // The answer can be to an announcement from before a pause.
        if self.announced.get(&tracker) != Some(&job) {
            return;
        }
        let is_expected =
            self.trackers.answer(tracker, answer.as_ref().map_err(Clone::clone), shared.now);
        if let (true, Ok(answer)) = (is_expected, answer) {
            self.add_peers(&answer.peers, Source::Tracker, shared);
        }
    }

    /// Notes addresses of peers.
    pub fn add_peers(&mut self, peers: &[SocketAddr], source: Source, shared: &mut Shared) {
        if source > Source::Itself && self.is_private() {
            return;
        }
        for peer in peers {
            self.contacts.add(*peer, source, shared.filter);
        }
        self.connect(shared);
    }

    /// Opens connections to more peers.
    fn connect(&mut self, shared: &mut Shared) {
        if !matches!(self.phase, Phase::Running) {
            return;
        }
        while self.peers.len() < shared.settings.connections_each
            && shared.links.len() < shared.settings.connections
            && shared.opening() < MOST_OPENING
        {
            let Some(address) = self.contacts.next(shared.now, &mut shared.random) else { return };
            self.add_link(address, shared);
        }
    }

    /// Does what the time requires, about once in each second.
    pub fn tick(&mut self, shared: &mut Shared) {
        if !matches!(self.phase, Phase::Running) {
            return;
        }
        if self.has_shared_enough(shared) {
            shared.report(Report::Shared(self.hash));
            return self.stop(Phase::Paused, shared);
        }
        while let Some((tracker, moment)) = self.trackers.due(shared.now) {
            self.announce(tracker, moment, shared);
        }
        if shared.settings.has_table && !self.is_private() && self.next_lookup <= shared.now {
            shared.lookups.insert(self.hash);
            self.lookups += 1;
            let is_short = self.contacts.len() == 0 || self.lookups < 2;
            self.next_lookup = shared.now + if is_short { SHORT_LOOKUP } else { LOOKUP };
        }
        self.tick_peers(shared);
        self.connect(shared);
        if self.is_changed && shared.now >= self.saved + SAVE {
            self.save(shared);
        }
    }

    /// Whether the upload has reached the ratio of the user.
    fn has_shared_enough(&self, shared: &Shared) -> bool {
        let Some(ratio) = shared.settings.ratio.filter(|_| !self.ignores_ratio) else {
            return false;
        };
        let wanted = u128::from(self.progress().0) * u128::from(ratio);
        self.is_complete() && u128::from(self.uploaded) * 100 >= wanted
    }

    /// Asks the trackers and the hash table for peers now.
    pub fn hurry(&mut self, shared: &mut Shared) {
        self.trackers.hurry(shared.now);
        self.contacts.hurry();
        self.next_lookup = shared.now;
        self.tick(shared);
    }
}

/// Whether a part of a file is on the disk.
fn is_there(sizes: &[Option<u64>], part: Part) -> bool {
    part.file.is_none_or(|file| {
        let size = sizes.get(file).copied().flatten();
        size.is_some_and(|size| part.start + u64::from(part.length) <= size)
    })
}

/// Returns the pieces of the files that the user wants.
fn wanted(info: &Info, skipped: &BTreeSet<usize>) -> Bits {
    let mut wanted = Bits::new(info.layout.count());
    for (file, extent) in info.layout.files().iter().enumerate() {
        if extent.is_stored && !skipped.contains(&file) {
            info.layout.pieces(file).for_each(|piece| _ = wanted.insert(piece));
        }
    }
    wanted
}
