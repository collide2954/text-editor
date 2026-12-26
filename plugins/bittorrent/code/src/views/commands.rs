//! The commands and the answers of the user.

use text_editor_interface::text::{plain_name, short};
use text_editor_interface::{Answer, Form, FromPlugin, Mirror, Place, ViewId};

use super::{LIST, Room, Views, item, short_name};
use crate::client::Addition;
use crate::hash::InfoHash;
use crate::magnet::Magnet;
use crate::metainfo::{LARGEST_TORRENT, Metainfo};
use crate::saved::Choices;
use crate::torrent::{Options, Torrent};

const NO_TORRENT: &str = "There is no torrent on this line";

/// The purpose of an answer.
#[derive(Clone, Copy, Debug)]
pub(super) enum Question {
    /// Whether the user knows that others see the address of this computer.
    Agreement {
        is_magnet: bool,
    },
    File,
    Magnet,
    Start(InfoHash),
    Remove {
        hash: InfoHash,
        deletes: bool,
    },
    Limit(Limit),
    Quit,
}

/// A number that the user can change.
#[derive(Clone, Copy, Debug)]
pub(super) enum Limit {
    Down,
    Up,
    Ratio,
}

impl Limit {
    /// Reads the answer of the user. An empty one stands for no limit.
    fn read(self, text: &str) -> Result<Option<u64>, String> {
        if text.trim().is_empty() {
            return Ok(None);
        }
        // A ratio is saved in percent, and a speed is in kB.
        let factor = if matches!(self, Self::Ratio) { 100.0 } else { 1024.0 };
        let number = text.trim().replace(',', ".").parse::<f64>().ok();
        let number = number.map(|number| (number * factor).round());
        #[expect(clippy::cast_possible_truncation, reason = "the range is checked")]
        #[expect(clippy::cast_sign_loss, reason = "the range is checked")]
        let number = number.filter(|number| (0.0..1e12).contains(number)).map(|one| one as u64);
        let is_ratio = matches!(self, Self::Ratio);
        let number = number.filter(|number| is_ratio || *number > 0);
        number.map(Some).ok_or_else(|| format!("{} is not a number for a limit", plain_name(text)))
    }

    fn get(self, choices: &Choices) -> Option<u64> {
        match self {
            Self::Down => choices.down,
            Self::Up => choices.up,
            Self::Ratio => choices.ratio.map(u64::from),
        }
    }

    fn set(self, choices: &mut Choices, value: Option<u64>) {
        match self {
            Self::Down => choices.down = value,
            Self::Up => choices.up = value,
            Self::Ratio => choices.ratio = value.and_then(|value| value.try_into().ok()),
        }
    }
}

/// Returns the number as the user writes it.
fn write(limit: Limit, value: Option<u64>) -> String {
    match (limit, value) {
        (_, None) => String::new(),
        (Limit::Ratio, Some(value)) => format!("{}.{:02}", value / 100, value % 100),
        (_, Some(value)) => (value / 1024).to_string(),
    }
}

impl Views<'_> {
    pub(super) fn run(&mut self, command: &str, place: Option<&Place>) {
        match command {
            "bittorrent" => self.show_list(),
            "bittorrent-add" => self.add(false),
            "bittorrent-add-magnet" => self.add(true),
            "bittorrent-limit-download" => self.ask_for_limit(Limit::Down),
            "bittorrent-limit-upload" => self.ask_for_limit(Limit::Up),
            "bittorrent-limit-ratio" => self.ask_for_limit(Limit::Ratio),
            "bittorrent-quit" if self.running() == 0 => self.has_ended = true,
            "bittorrent-quit" => {
                let label = "Stop all torrents until the next start?".into();
                self.ask(Question::Quit, label, Form::Confirmation);
            }
            command => {
                let Some(place) = place else { return };
                let room = self.rooms.iter().find(|room| room.view == place.view);
                let hash = match room {
                    Some(room) => Some(room.hash),
                    None => self.torrent_at(place),
                };
                match hash {
                    Some(hash) if room.is_some() && command == "bittorrent-open" => {
                        self.toggle_file(hash, place.item);
                    }
                    Some(hash) => self.run_for(command, hash),
                    None => self.say(NO_TORRENT),
                }
            }
        }
    }

    fn torrent_at(&self, place: &Place) -> Option<InfoHash> {
        self.engine.look(|client| {
            let mut torrents = client.torrents().map(|torrent| torrent.hash);
            torrents.find(|hash| Some(item(*hash)) == place.item)
        })
    }

    fn run_for(&mut self, command: &str, hash: InfoHash) {
        match command {
            "bittorrent-open" => self.show_torrent(hash),
            "bittorrent-start" => self.start_or_pause(hash),
            "bittorrent-remove" => self.ask_to_remove(hash, false),
            "bittorrent-delete" => self.ask_to_remove(hash, true),
            "bittorrent-check" => {
                if self.is_new(hash) {
                    self.offer(hash);
                } else {
                    self.act(|client, now| client.check(hash, now));
                }
            }
            "bittorrent-find-peers" => {
                self.act(|client, now| client.hurry(hash, now));
                self.say("Requesting more peers");
            }
            "bittorrent-select-all" => self.toggle_all(hash),
            _ => {}
        }
    }

    pub(super) fn use_answer(&mut self, question: Question, answer: Answer) {
        match (question, answer) {
            (Question::Agreement { is_magnet }, Answer::Confirmed(true)) => {
                self.choose(|choices| choices.has_agreed = true);
                self.add(is_magnet);
            }
            (Question::File, Answer::File(file)) => {
                if file.size > LARGEST_TORRENT {
                    self.say("The file is too large for a torrent file");
                } else {
                    self.read(file);
                }
            }
            (Question::Magnet, Answer::Text(link)) => self.add_magnet(&link),
            (Question::Start(hash), Answer::Confirmed(true)) => {
                self.act(|client, now| client.resume(hash, now));
            }
            (Question::Start(_), Answer::Confirmed(false)) => {
                self.say("Not started. RET shows the files, and d removes the torrent");
            }
            (Question::Remove { hash, deletes }, Answer::Confirmed(true)) => {
                self.act(|client, now| client.remove(hash, deletes, now));
            }
            (Question::Limit(limit), Answer::Text(text)) => match limit.read(&text) {
                Ok(value) => {
                    self.choose(|choices| limit.set(choices, value));
                    let choices = self.choices;
                    self.act(|client, now| {
                        client.set(choices.apply(client.settings().clone()), now);
                    });
                }
                Err(message) => self.say(message),
            },
            (Question::Quit, Answer::Confirmed(true)) => self.has_ended = true,
            _ => {}
        }
    }

    fn show_list(&mut self) {
        if self.list.is_none() {
            self.list = Some(Mirror::default());
            self.goal = self.engine.look(|client| Some(client.torrents().next()?.hash));
        }
        self.later.push(FromPlugin::Show { view: LIST });
        for hash in std::mem::take(&mut self.described) {
            self.offer(hash);
        }
    }

    fn show_torrent(&mut self, hash: InfoHash) {
        let name = self.engine.look(|client| client.torrent(hash).map(short_name));
        let known = self.rooms.iter().find(|room| room.hash == hash).map(|room| room.view);
        let view = known.unwrap_or(ViewId(self.next_view));
        if let (None, Some(name)) = (known, name) {
            self.next_view += 1;
            let name = format!("*bittorrent: {name}*");
            self.rooms.push(Room {
                hash,
                view,
                name,
                mirror: Mirror::default(),
                has_cursor: false,
            });
        }
        self.later.push(FromPlugin::Show { view });
    }

    /// Shows the prompt for a new torrent. The first time, the user learns what others see.
    fn add(&mut self, is_magnet: bool) {
        if !self.choices.has_agreed {
            let label =
                "Others see the IP address of this computer while a torrent runs. Continue?";
            self.ask(Question::Agreement { is_magnet }, label.into(), Form::Confirmation);
        } else if is_magnet {
            let form = Form::Text { initial: String::new() };
            self.ask(Question::Magnet, "Magnet link: ".into(), form);
        } else {
            self.ask(Question::File, "Torrent file: ".into(), Form::File);
        }
    }

    fn add_magnet(&mut self, link: &str) {
        let result = Magnet::read(link).and_then(|magnet| {
            let options = Options { waits: true, ..Options::default() };
            let addition = Addition::Magnet(magnet);
            self.engine.act(|client, now| client.add(addition, options, now))
        });
        match result {
            Ok(hash) => {
                self.goal = Some(hash);
                self.say("Waiting for the names and sizes of the files from other peers");
            }
            Err(message) => self.say(message),
        }
    }

    pub(super) fn add_file(&mut self, file: &[u8]) {
        let result = Metainfo::read(file).and_then(|file| {
            let options = Options { is_paused: true, ..Options::default() };
            let addition = Addition::File(Box::new(file));
            self.engine.act(|client, now| client.add(addition, options, now))
        });
        match result {
            Ok(hash) => {
                self.goal = Some(hash);
                self.offer(hash);
            }
            Err(message) => self.say(message),
        }
    }

    /// Whether the client has not created a file of the torrent yet.
    fn is_new(&self, hash: InfoHash) -> bool {
        let is_new = |torrent: &Torrent| {
            torrent.info.is_some() && torrent.place().is_none() && !torrent.is_running()
        };
        self.engine.look(|client| client.torrent(hash).is_some_and(is_new))
    }

    /// Asks before the start of a new torrent.
    pub(super) fn offer(&mut self, hash: InfoHash) {
        let label = self.engine.look(|client| client.torrent(hash).map(offer));
        if let Some(label) = label {
            self.ask(Question::Start(hash), label, Form::Confirmation);
        }
    }

    fn start_or_pause(&mut self, hash: InfoHash) {
        let is_running =
            self.engine.look(|client| client.torrent(hash).is_some_and(Torrent::is_running));
        if is_running {
            self.act(|client, now| client.pause(hash, now));
        } else if self.is_new(hash) {
            self.offer(hash);
        } else {
            self.act(|client, now| client.resume(hash, now));
        }
    }

    fn ask_to_remove(&mut self, hash: InfoHash, deletes: bool) {
        let label = self.engine.look(|client| {
            let torrent = client.torrent(hash)?;
            let name = short_name(torrent);
            Some(match torrent.place() {
                Some(_) if deletes => {
                    let size = short(torrent.selection().1);
                    format!("Remove {name} and delete its downloaded files ({size})?")
                }
                Some(_) => format!("Remove {name} from the list? The files stay."),
                None => format!("Remove {name} from the list?"),
            })
        });
        if let Some(label) = label {
            self.ask(Question::Remove { hash, deletes }, label, Form::Confirmation);
        }
    }

    fn ask_for_limit(&mut self, limit: Limit) {
        let label = match limit {
            Limit::Down => "Download limit in kB/s, or nothing for no limit: ",
            Limit::Up => "Upload limit in kB/s, or nothing for no limit: ",
            Limit::Ratio => "Stop after this ratio of upload to size, or nothing to never stop: ",
        };
        let initial = write(limit, limit.get(&self.choices));
        self.ask(Question::Limit(limit), label.into(), Form::Text { initial });
    }

    /// Selects a file of a torrent, or leaves it out.
    fn toggle_file(&mut self, hash: InfoHash, item: Option<u64>) {
        let file = item.and_then(|item| usize::try_from(item).ok());
        let Some(file) = file else { return self.say("There is no file on this line") };
        let skipped = self.engine.look(|client| Some(client.torrent(hash)?.skipped.clone()));
        let Some(mut skipped) = skipped else { return };
        if !skipped.remove(&file) {
            skipped.insert(file);
        }
        self.act(|client, now| client.select(hash, skipped, now));
    }

    /// Selects all files, or leaves all out if they are selected.
    fn toggle_all(&mut self, hash: InfoHash) {
        let skipped = self.engine.look(|client| {
            let torrent = client.torrent(hash)?;
            let count = torrent.info.as_ref()?.files.len();
            let is_all = torrent.skipped.is_empty();
            Some(if is_all { (0..count).collect() } else { std::collections::BTreeSet::new() })
        });
        match skipped {
            Some(skipped) => self.act(|client, now| client.select(hash, skipped, now)),
            None => self.say("The files are not known yet"),
        }
    }
}

/// Returns the question before a download.
fn offer(torrent: &Torrent) -> String {
    let count = torrent.info.as_ref().map_or(0, |info| {
        let files = info.files.iter().enumerate();
        files.filter(|(file, own)| !own.is_ignored && !torrent.skipped.contains(file)).count()
    });
    let (name, size) = (short_name(torrent), short(torrent.selection().0));
    let files = if count == 1 { "1 file".into() } else { format!("{count} files") };
    format!("Download {name} ({files}, {size}) to the downloads folder?")
}
