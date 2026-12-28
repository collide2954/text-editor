//! The loops that run next to the commands of the user.

use std::pin::pin;
use std::time::Duration;

use text_editor_interface::{FromPlugin, ViewId, cell, skeleton};
use tokio::select;
use tokio::time::{Instant, sleep, sleep_until};

use super::commands::title;
use super::{Desk, Order, Task, Wish};
use crate::api::{Action, Failure};
use crate::model::{Playback, Track};
use crate::view::{Item, LIST, NOW};

/// The time between two requests for the state while something plays.
pub const PERIOD: Duration = Duration::from_secs(10);
/// The times of the requests after a command, each after the one before. The first answers can still have
/// the old state, and then another request follows.
const CHECKS: [Duration; 3] =
    [Duration::from_millis(500), Duration::from_millis(1000), Duration::from_millis(2000)];
/// The time after the end of a track in which Spotify starts the next one.
const CHANGE: Duration = Duration::from_millis(1000);
/// The longest time between two attempts without a connection.
const LONGEST: Duration = Duration::from_mins(5);
/// The number of lines below the visible ones that load in advance.
const AHEAD: usize = 20;
/// The maximum number of entries in a list.
const MOST: usize = 20_000;

impl Desk {
    /// Requests the state after a time, in place of the request that is planned.
    pub(super) fn schedule(&self, after: Duration) {
        self.due.set(Some(Instant::now() + after));
        self.scheduled.notify_one();
    }

    /// Plans the next request. There is none if nothing plays or if no window shows it.
    pub(super) fn schedule_next(&self) {
        let now = Instant::now();
        let change = self.player.borrow().rest(now).map(|rest| {
            // Spotify can still report a track that is over.
            if rest == 0 { PERIOD } else { Duration::from_millis(rest) + CHANGE }
        });
        let after = if self.is_visible(NOW) {
            change.map(|change| change.min(PERIOD))
        } else {
            change.filter(|_| self.is_visible(LIST))
        };
        self.due.set(after.map(|after| now + after));
        self.scheduled.notify_one();
    }

    /// Requests the state whenever it is due.
    pub(super) async fn watch(&self) {
        loop {
            let due = self.due.get();
            select! {
                biased;
                () = self.scheduled.notified() => continue,
                () = sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {}
            }
            self.due.set(None);
            let count = self.count.get();
            let mut update = pin!(self.update());
            loop {
                select! {
                    biased;
                    () = &mut update => break,
                    // A command does not wait for an answer from before it.
                    () = self.scheduled.notified() => if self.count.get() != count { break },
                }
            }
        }
    }

    async fn update(&self) {
        let count = self.count.get();
        let answer = self.api.playback().await;
        // A command has changed the state since then, and has planned another request.
        if self.count.get() != count {
            return;
        }
        match answer {
            Ok(playback) => {
                let is_settled = self.set_state(playback);
                let check = self.checks.get();
                if let Some(after) = CHECKS.get(check).filter(|_| !is_settled) {
                    self.checks.set(check + 1);
                    self.schedule(*after);
                } else {
                    self.player.borrow_mut().give_up();
                    self.schedule_next();
                    if self.announces.take() {
                        self.say(self.summary());
                    }
                }
            }
            Err(failure) => self.fail(failure),
        }
        self.draw(NOW);
        self.draw(LIST);
    }

    /// Handles a failure of a request for the state. The next attempt is later each time.
    fn fail(&self, failure: Failure) {
        if self.announces.take() {
            self.say(failure.to_string());
        }
        let failures = self.failures.get();
        self.failures.set(failures + 1);
        let after = match &failure {
            Failure::TooMany { seconds, .. } => Some(Duration::from_secs(*seconds)),
            Failure::Offline(_) | Failure::Broken(_) => {
                Some((PERIOD * 2_u32.saturating_pow(failures.min(8))).min(LONGEST))
            }
            _ => None,
        };
        let after = after.filter(|_| self.is_visible(NOW) || self.is_visible(LIST));
        self.problem.replace(Some(failure));
        self.updated.set(None);
        self.due.set(after.map(|after| Instant::now() + after));
        self.scheduled.notify_one();
    }

    /// Handles the state from Spotify. Returns whether it has the results of all commands.
    fn set_state(&self, playback: Option<Playback>) -> bool {
        let uri = || self.player.borrow().track().and_then(|track| track.uri.clone());
        let old = uri();
        let is_settled = self.player.borrow_mut().receive(playback, Instant::now());
        self.updated.set(Some(Instant::now()));
        self.problem.replace(None);
        self.failures.set(0);
        if uri() != old {
            self.is_queue_old.set(true);
            self.is_saved_known.set(false);
        }
        let old = self.cover.borrow_mut().select(self.player.borrow().track());
        if let Some(message) = old {
            self.tell(message);
        }
        self.uncovered.notify_one();
        self.details.notify_one();
        self.ticked.notify_one();
        is_settled
    }

    /// Returns the state in one line, for a command without a view.
    fn summary(&self) -> String {
        let player = self.player.borrow();
        match (player.playback(), player.track()) {
            (None, _) => Failure::NoDevice.to_string(),
            (Some(_), None) => "Spotify plays an advertisement".into(),
            (Some(own), Some(track)) if own.is_playing => {
                format!("Playing {} on Spotify", title(track))
            }
            (Some(_), Some(track)) => format!("Paused {} on Spotify", title(track)),
        }
    }

    /// Runs the commands for the player one after the other, because Spotify does not promise their order.
    pub(super) async fn act(&self) {
        loop {
            let order = self.orders.borrow_mut().pop_front();
            let Some(order) = order else {
                self.ordered.notified().await;
                continue;
            };
            let session = self.session.get();
            let result = self.perform(&order).await;
            if self.session.get() != session {
                continue;
            }
            self.count.set(self.count.get() + 1);
            self.checks.set(1);
            match result {
                Ok(action) => {
                    if matches!(action, Action::Save(..) | Action::Remove(..)) {
                        self.schedule_next();
                        continue;
                    }
                    self.is_queue_old.set(true);
                    if order.is_outside {
                        self.announces.set(true);
                    }
                    self.schedule(CHECKS[0]);
                }
                Err(failure) => self.refuse(order, &failure),
            }
        }
    }

    /// Runs a command, and returns it.
    async fn perform(&self, order: &Order) -> Result<Action, Failure> {
        let action = match &order.wish {
            Wish::Do(action) => action.clone(),
            Wish::Toggle => {
                if order.device.is_none() {
                    let session = self.session.get();
                    let playback = self.api.playback().await?;
                    if self.session.get() != session {
                        return Err(Failure::SignedOut);
                    }
                    self.set_state(playback);
                }
                let mut player = self.player.borrow_mut();
                let action = if player.is_playing() { Action::Pause } else { Action::Play };
                player.expect(&action, Instant::now());
                action
            }
        };
        self.api.act(&action, order.device.as_deref()).await?;
        match &action {
            Action::Add(_, title) => self.say(format!("{title} is in the queue on Spotify")),
            Action::Save(_, title) => self.say(format!("Saved {title} on Spotify")),
            Action::Remove(_, title) => {
                self.say(format!("Removed {title} from your library on Spotify"));
            }
            _ => {}
        }
        Ok(action)
    }

    /// Ends all commands after a failure, because the later ones depend on the first.
    fn refuse(&self, order: Order, failure: &Failure) {
        self.orders.borrow_mut().clear();
        self.player.borrow_mut().give_up();
        self.updated.set(None);
        if self.is_visible(NOW) || self.is_visible(LIST) {
            self.schedule(Duration::ZERO);
        }
        let can_start = !matches!(
            order.wish,
            Wish::Do(
                Action::Pause
                    | Action::Seek(_)
                    | Action::Volume(_)
                    | Action::Shuffle(_)
                    | Action::Repeat(_)
                    | Action::Move(_)
            )
        );
        if *failure == Failure::NoDevice && order.device.is_none() && can_start {
            let _ = self.tasks.send(Task::ChooseDevice(order));
        } else {
            self.say(failure.to_string());
        }
    }

    /// Moves the progress once in a second, without a request.
    pub(super) async fn tick(&self) {
        loop {
            let after = {
                let player = self.player.borrow();
                let is_running = player.is_playing() && self.is_visible(NOW);
                let part = player.position(Instant::now()) % 1000;
                is_running.then(|| Duration::from_millis(1000 - part))
            };
            select! {
                biased;
                () = self.ticked.notified() => {}
                () = sleep(after.unwrap_or_default()), if after.is_some() => self.draw(NOW),
            }
        }
    }

    /// Reads the next tracks, and whether the present one is saved. Both change only with the track or
    /// with a command.
    pub(super) async fn load_details(&self) {
        loop {
            self.details.notified().await;
            if !self.is_visible(NOW) || self.player.borrow().playback().is_none() {
                continue;
            }
            // Without an answer, the view only lacks these lines.
            let session = self.session.get();
            if self.is_queue_old.replace(false)
                && let Ok(queue) = self.api.queue().await
                && self.session.get() == session
            {
                self.player.borrow_mut().queue = Some(queue);
                self.draw(NOW);
            }
            let track = self.player.borrow().track().and_then(|track| track.uri.clone());
            if let Some(track) = track
                && !self.is_saved_known.replace(true)
                && let Ok(is_saved) = self.api.is_saved(&track).await
            {
                let mut player = self.player.borrow_mut();
                if player.track().is_some_and(|own| own.uri.as_ref() == Some(&track)) {
                    player.is_saved = Some(is_saved);
                }
                drop(player);
                self.draw(NOW);
            }
        }
    }

    pub(super) async fn load_cover(&self) {
        loop {
            let address = self.cover.borrow().missing().filter(|_| self.is_visible(NOW));
            let Some(address) = address else {
                self.uncovered.notified().await;
                continue;
            };
            let bytes = self.api.picture(&address).await;
            let picture = self.cover.borrow_mut().receive(&address, bytes.as_deref());
            if let Some(message) = picture {
                self.tell(message);
            }
            self.draw(NOW);
        }
    }

    /// Reads the next part of a list when the user comes near its end.
    pub(super) async fn load_pages(&self) {
        loop {
            self.scrolled.notified().await;
            while self.load_playlists().await || self.load_tracks().await {}
        }
    }

    /// Whether the window shows the last loaded lines of a view.
    fn is_near_end(&self, view: ViewId) -> bool {
        let views = self.views.borrow();
        let lines = views.get(&view).and_then(|mirror| {
            let last = mirror.view()?.lines.iter().rposition(|line| !skeleton::is_pending(line));
            Some(last.map_or(0, |last| last + 1))
        });
        let end = self.visible.borrow().get(&view).map(|visible| visible.end as usize);
        end.is_some_and(|end| end + AHEAD >= lines.unwrap_or_default())
    }

    async fn load_playlists(&self) -> bool {
        let start = {
            let own = self.shelf.borrow();
            let is_over = own.has_more == Some(false) || own.problem.is_some();
            if is_over || !self.is_near_end(NOW) {
                return false;
            }
            own.read
        };
        let session = self.session.get();
        let page = self.api.playlists(start).await;
        let mut own = self.shelf.borrow_mut();
        // The user has read the list again.
        if own.read != start || self.session.get() != session {
            return true;
        }
        match page {
            Ok(page) => {
                own.read += page.entries.len();
                own.has_more = Some(page.has_more && !page.entries.is_empty() && own.read < MOST);
                own.playlists.extend(page.entries.into_iter().flatten());
            }
            Err(failure) => own.problem = Some(failure.to_string()),
        }
        drop(own);
        self.draw(NOW);
        true
    }

    async fn load_tracks(&self) -> bool {
        let (uri, start) = {
            let list = self.list.borrow();
            let Some(list) = list.as_ref().filter(|list| list.has_more && list.problem.is_none())
            else {
                return false;
            };
            if list.goal.is_none() && !self.is_near_end(LIST) {
                return false;
            }
            (list.uri.clone(), list.tracks.len())
        };
        let page = self.api.tracks(&uri, start).await;
        let line = {
            let mut list = self.list.borrow_mut();
            // The user has opened another list, or this one again.
            let Some(list) =
                list.as_mut().filter(|list| list.uri == uri && list.tracks.len() == start)
            else {
                return true;
            };
            match page {
                Ok(page) => {
                    let is_empty = page.entries.is_empty();
                    list.tracks.extend(page.entries);
                    list.has_more = page.has_more && !is_empty && list.tracks.len() < MOST;
                }
                Err(failure) => {
                    list.problem = Some(match failure {
                        Failure::Missing => format!("{failure}. RET plays it"),
                        failure => failure.to_string(),
                    });
                }
            }
            let is_goal = |own: &Option<Track>| {
                list.goal.is_some() && own.as_ref().is_some_and(|own| own.uri == list.goal)
            };
            let line = list.tracks.iter().position(is_goal);
            if line.is_some() || !list.has_more || list.problem.is_some() {
                list.goal = None;
            }
            line
        };
        self.draw(LIST);
        self.go_to(line);
        true
    }

    /// Moves the cursor to a track of the list.
    fn go_to(&self, track: Option<usize>) {
        let views = self.views.borrow();
        let view = views.get(&LIST).and_then(|mirror| mirror.view());
        let is_track = |item: Option<u64>| {
            item.and_then(Item::read).is_some_and(|item| Some(item) == track.map(Item::Track))
        };
        let line = view.and_then(|view| view.lines.iter().position(|line| is_track(line.item)));
        if let Some(line) = line.and_then(|line| u32::try_from(line).ok()) {
            self.tell(FromPlugin::Go { view: LIST, line, cell: cell(2) });
        }
    }
}
