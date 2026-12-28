//! The commands of the user.

use std::time::Duration;

use text_editor_interface::{Answer, Choice, Form, FromPlugin, Place};
use tokio::time::Instant;

use super::workers::PERIOD;
use super::{Desk, Order, Wish, Work};
use crate::api::{Action, Failure};
use crate::model::{Playback, Playlist, Track};
use crate::player::{clock, read_clock};
use crate::uri::{Kind, Uri};
use crate::view::{Item, LIST, List, NOW, SETUP, Shelf, Step};

/// The distance of `f` and `b` in milliseconds.
const STEP: u64 = 15_000;
/// The change of the volume in percent.
const LOUDER: u8 = 5;
const NO_TRACK: &str = "The cursor is not at a track";
const NOT_SHARED: &str = "This is a file on one device, which the Web API cannot use";
const NO_DEVICE: &str = "Spotify does not run on any of your devices. Start it, and try again";

/// The thing at the cursor.
enum Target {
    Track(Track),
    Playlist(Playlist),
    /// The list that is open.
    List(Uri),
}

/// Returns a name that no other choice has.
pub fn unique(name: &str, choices: &[Choice]) -> String {
    let is_free = |name: &str| choices.iter().all(|choice| choice.name != name);
    let name = if name.trim().is_empty() { "?" } else { name };
    let numbered = (2..).map(|number| format!("{name} {number}"));
    let mut names = std::iter::once(name.to_owned()).chain(numbered);
    names.find(|name| is_free(name)).unwrap_or_default()
}

/// Returns the title and the artists of a track.
pub fn title(track: &Track) -> String {
    if track.artists.is_empty() {
        track.title.clone()
    } else {
        format!("{}, {}", track.title, track.artists)
    }
}

/// Returns the item at the cursor in one of the views.
fn item_at(place: Option<&Place>) -> Item {
    let item = place.and_then(|place| Item::read(place.item?));
    let is_list = place.is_some_and(|place| place.view == LIST);
    item.unwrap_or(if is_list { Item::All } else { Item::Present })
}

impl Desk {
    /// Starts a command, and returns the part that waits for an answer.
    pub(super) fn start(&self, command: String, place: Option<Place>) -> Option<Work<'_>> {
        let item = item_at(place.as_ref());
        let report = |result: Result<(), String>| {
            if let Err(reason) = result {
                self.say(reason);
            }
        };
        match command.as_str() {
            "spotify-view-toggle" => self.toggle(false),
            "spotify-view-next" => self.order(Action::Next, false),
            "spotify-view-previous" => self.order(Action::Previous, false),
            "spotify-forward" => report(self.seek_by(STEP, true)),
            "spotify-back" => report(self.seek_by(STEP, false)),
            "spotify-louder" => report(self.change_volume(true)),
            "spotify-quieter" => report(self.change_volume(false)),
            "spotify-shuffle" => {
                report(self.with_playback(|own| Action::Shuffle(!own.is_shuffled)));
            }
            "spotify-repeat" => {
                report(self.with_playback(|own| Action::Repeat(own.repeat.next())));
            }
            "spotify-browse" => report(self.browse(item)),
            "spotify-add" => report(self.add(item)),
            "spotify-open" => report(self.open(item)),
            "spotify-refresh" => self.refresh(place.is_some_and(|place| place.view == LIST)),
            "spotify-dashboard" => {
                self.tell(FromPlugin::Browse("https://developer.spotify.com/dashboard".into()));
            }
            "spotify" => return Some(Box::pin(self.open_player())),
            "spotify-toggle" | "spotify-next" | "spotify-previous" => {
                return Some(Box::pin(self.control(command)));
            }
            "spotify-sign-out" => return Some(Box::pin(self.sign_out())),
            "spotify-seek" => return Some(Box::pin(self.seek())),
            "spotify-device" => return Some(Box::pin(self.choose_device(None))),
            "spotify-search" => return Some(Box::pin(self.search())),
            "spotify-save" => return Some(Box::pin(self.save(item))),
            "spotify-client-id" => return Some(Box::pin(self.enter_client())),
            "spotify-sign-in" => return Some(Box::pin(self.sign_in())),
            "spotify-paste-address" => return Some(Box::pin(self.paste_address())),
            _ => {}
        }
        None
    }

    /// Shows the player, or the steps of the sign-in without one.
    async fn open_player(&self) -> Result<(), String> {
        self.api.account.load(&self.api.calls).await?;
        if !self.api.account.is_signed_in() {
            if let Some(problem) = self.api.account.problem() {
                self.step.replace(Step::Failed(match problem {
                    Failure::WrongClient => {
                        "Spotify does not accept the client ID. Press i to change it".into()
                    }
                    _ => "The last sign-in has ended. This happens after 180 days, or when you \
                          remove the access. Press s to sign in again"
                        .into(),
                }));
            }
            self.show(SETUP);
            return Ok(());
        }
        self.show_player();
        Ok(())
    }

    pub(super) fn show_player(&self) {
        self.show(NOW);
        self.scrolled.notify_one();
    }

    /// Runs a command that works without a view.
    async fn control(&self, command: String) -> Result<(), String> {
        self.api.account.load(&self.api.calls).await?;
        match command.as_str() {
            "spotify-next" => self.order(Action::Next, true),
            "spotify-previous" => self.order(Action::Previous, true),
            _ => self.toggle(true),
        }
        Ok(())
    }

    async fn sign_out(&self) -> Result<(), String> {
        self.stop_browser();
        self.step.replace(Step::SignedOut);
        for view in [NOW, LIST] {
            self.close(view);
        }
        self.clear();
        self.api.account.forget(&self.api.calls).await?;
        self.draw(SETUP);
        self.say(
            "Signed out. The app keeps its permission until you remove it on spotify.com/account/apps"
                .into(),
        );
        Ok(())
    }

    /// Forgets everything about an account, also in answers that are still on their way.
    pub(super) fn clear(&self) {
        self.session.set(self.session.get() + 1);
        self.count.set(self.count.get() + 1);
        self.orders.borrow_mut().clear();
        self.player.take();
        self.shelf.replace(Shelf::default());
        self.list.replace(None);
        self.problem.replace(None);
        self.due.set(None);
        self.updated.set(None);
        self.announces.set(false);
        self.is_queue_old.set(true);
        self.is_saved_known.set(false);
        let picture = self.cover.borrow_mut().select(None);
        if let Some(message) = picture {
            self.tell(message);
        }
    }

    /// Adds a command to the queue. One that only sets a value replaces an earlier one that waits.
    pub(super) fn order(&self, action: Action, is_outside: bool) {
        self.player.borrow_mut().expect(&action, Instant::now());
        self.push(Order { wish: Wish::Do(action), device: None, is_outside });
        self.draw(NOW);
        self.ticked.notify_one();
    }

    fn push(&self, order: Order) {
        let value = |order: &Order| match &order.wish {
            Wish::Do(
                action @ (Action::Seek(_)
                | Action::Volume(_)
                | Action::Shuffle(_)
                | Action::Repeat(_)),
            ) => Some(std::mem::discriminant(action)),
            // Both of them set the same value.
            Wish::Do(Action::Play | Action::Pause) => Some(std::mem::discriminant(&Action::Play)),
            _ => None,
        };
        let mut orders = self.orders.borrow_mut();
        orders.retain(|old| value(old).is_none() || value(old) != value(&order));
        orders.push_back(order);
        self.ordered.notify_one();
    }

    fn toggle(&self, is_outside: bool) {
        let is_known = {
            let player = self.player.borrow();
            let is_fresh = self.updated.get().is_some_and(|at| at.elapsed() < PERIOD);
            player.playback().is_some() && (is_fresh || self.is_visible(NOW))
        };
        if !is_known {
            self.push(Order { wish: Wish::Toggle, device: None, is_outside });
            return;
        }
        let is_playing = self.player.borrow().is_playing();
        self.order(if is_playing { Action::Pause } else { Action::Play }, is_outside);
    }

    /// Orders a command that depends on the state.
    fn with_playback(&self, action: impl FnOnce(&Playback) -> Action) -> Result<(), String> {
        let action = self.player.borrow().playback().map(action);
        self.order(action.ok_or_else(|| Failure::NoDevice.to_string())?, false);
        Ok(())
    }

    fn seek_by(&self, step: u64, is_forward: bool) -> Result<(), String> {
        let position = self.player.borrow().position(Instant::now());
        self.with_playback(|_| {
            Action::Seek(if is_forward { position + step } else { position.saturating_sub(step) })
        })
    }

    async fn seek(&self) -> Result<(), String> {
        let (position, length) = {
            let player = self.player.borrow();
            let track = player.track().ok_or("No track plays")?;
            (player.position(Instant::now()), track.length)
        };
        let label = format!("Go to (now {} of {}): ", clock(position), clock(length));
        let form = Form::Text { initial: String::new() };
        let Some(Answer::Text(text)) = self.questions.ask(label, form).await else { return Ok(()) };
        let position = read_clock(&text).ok_or("A time has a form such as 1:30")?;
        if position > length {
            return Err(format!("The track ends at {}", clock(length)));
        }
        self.order(Action::Seek(position), false);
        Ok(())
    }

    fn change_volume(&self, is_louder: bool) -> Result<(), String> {
        let volume = {
            let player = self.player.borrow();
            let device = &player.playback().ok_or_else(|| Failure::NoDevice.to_string())?.device;
            device.volume.filter(|_| device.has_volume).ok_or_else(|| {
                format!("The volume of {} can only be changed on the device itself", device.name)
            })?
        };
        let volume =
            if is_louder { (volume + LOUDER).min(100) } else { volume.saturating_sub(LOUDER) };
        self.order(Action::Volume(volume), false);
        Ok(())
    }

    /// Lets the user choose a device, and continues there. With an order, that one runs on the device.
    pub(super) async fn choose_device(&self, order: Option<Order>) -> Result<(), String> {
        let devices = self.api.devices().await.map_err(|failure| failure.to_string())?;
        if devices.is_empty() {
            return Err(NO_DEVICE.into());
        }
        let mut choices: Vec<Choice> = Vec::new();
        for device in &devices {
            let help = if device.is_active { "active" } else { "" }.to_owned();
            let name = unique(&device.name, &choices);
            choices.push(Choice { name, detail: device.kind.clone(), help });
        }
        let label = if order.is_some() { "No device is active. Play on: " } else { "Play on: " };
        let form = Form::Choice { choices: choices.clone() };
        let Some(Answer::Text(name)) = self.questions.ask(label.into(), form).await else {
            return Ok(());
        };
        let index = choices.iter().position(|choice| choice.name == name);
        let device = index.and_then(|index| devices.into_iter().nth(index)).ok_or(NO_DEVICE)?;
        match order {
            Some(order) => self.push(Order { device: device.id, ..order }),
            None => self.order(Action::Move(device), false),
        }
        Ok(())
    }

    fn target(&self, item: Item) -> Option<Target> {
        let track = |track: Option<&Track>| track.cloned().map(Target::Track);
        match item {
            Item::Present => track(self.player.borrow().track()),
            Item::Queued(index) => track(self.player.borrow().queue.iter().flatten().nth(index)),
            Item::Playlist(index) => {
                self.shelf.borrow().playlists.get(index).cloned().map(Target::Playlist)
            }
            Item::Track(index) => track(self.list.borrow().as_ref()?.track(index)),
            Item::All => Some(Target::List(self.list.borrow().as_ref()?.uri.clone())),
        }
    }

    /// Opens the thing at the cursor. In a list, it plays.
    fn open(&self, item: Item) -> Result<(), String> {
        match (item, self.target(item)) {
            (Item::Track(index), Some(Target::Track(_))) => {
                let list = self.list.borrow().as_ref().map(|list| list.uri.clone());
                self.order(Action::PlayFrom(list.ok_or(NO_TRACK)?, Some(index)), false);
            }
            (Item::All, Some(Target::List(uri))) => self.order(Action::PlayFrom(uri, None), false),
            (_, Some(Target::Playlist(Playlist { uri, name, owner, .. }))) => {
                self.open_list(List::new(uri, name, owner));
            }
            (_, Some(Target::Track(track))) => return self.open_album(&track),
            _ => return Err(NO_TRACK.into()),
        }
        Ok(())
    }

    pub(super) fn open_album(&self, track: &Track) -> Result<(), String> {
        let album = track.album_uri.clone().filter(|uri| uri.kind == Kind::Album);
        let album = album.ok_or("This track does not have an album on Spotify")?;
        let mut list = List::new(album, track.album.clone(), track.artists.clone());
        list.goal.clone_from(&track.uri);
        self.open_list(list);
        Ok(())
    }

    /// Shows a playlist or an album at once, and loads its tracks after that.
    pub(super) fn open_list(&self, list: List) {
        self.list.replace(Some(list));
        // The cursor starts at the first line, and not at the line in the last list.
        self.views.borrow_mut().remove(&LIST);
        self.show(LIST);
        self.scrolled.notify_one();
    }

    fn browse(&self, item: Item) -> Result<(), String> {
        let page = match self.target(item).ok_or(NO_TRACK)? {
            Target::Track(track) => track.uri.ok_or(NOT_SHARED)?.page(),
            Target::Playlist(playlist) => playlist.uri.page(),
            Target::List(uri) => uri.page(),
        };
        self.tell(FromPlugin::Browse(page));
        Ok(())
    }

    fn add(&self, item: Item) -> Result<(), String> {
        let Some(Target::Track(track)) = self.target(item) else { return Err(NO_TRACK.into()) };
        let title = title(&track);
        self.order(Action::Add(track.uri.ok_or(NOT_SHARED)?, title), false);
        Ok(())
    }

    /// Saves a track. One that is saved already can be removed.
    async fn save(&self, item: Item) -> Result<(), String> {
        let Some(Target::Track(track)) = self.target(item) else { return Err(NO_TRACK.into()) };
        self.save_track(track).await
    }

    pub(super) async fn save_track(&self, track: Track) -> Result<(), String> {
        let title = title(&track);
        let uri = track.uri.ok_or(NOT_SHARED)?;
        if !self.api.is_saved(&uri).await.map_err(|failure| failure.to_string())? {
            self.order(Action::Save(uri, title), false);
            return Ok(());
        }
        let question = format!("{title} is saved on Spotify. Remove it from your library?");
        let answer = self.questions.ask(question, Form::Confirmation).await;
        if answer == Some(Answer::Confirmed(true)) {
            self.order(Action::Remove(uri, title), false);
        }
        Ok(())
    }

    /// Reads everything in a view again.
    fn refresh(&self, is_list: bool) {
        if is_list {
            if let Some(list) = self.list.borrow_mut().as_mut() {
                *list = List::new(list.uri.clone(), list.name.clone(), list.owner.clone());
            }
        } else {
            self.shelf.replace(Shelf::default());
            self.is_queue_old.set(true);
            self.is_saved_known.set(false);
        }
        self.schedule(Duration::ZERO);
        self.scrolled.notify_one();
    }
}
