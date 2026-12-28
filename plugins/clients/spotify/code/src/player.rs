//! The state of the player between two answers of Spotify.

use tokio::time::Instant;

use crate::api::Action;
use crate::model::{Playback, Repeat, Track};
use crate::uri::Uri;

/// The difference in milliseconds between two positions that can come from the time of a request.
const CLOSE: u64 = 3000;

/// The state after the last answer and the commands after it.
#[derive(Debug, Default)]
pub struct Player {
    playback: Option<Playback>,
    /// The time of the position in `playback`, or `None` before the first answer.
    at: Option<Instant>,
    hopes: Hopes,
    /// The next tracks, or `None` before the first answer.
    pub queue: Option<Vec<Track>>,
    /// Whether the track is in the library, if this is known.
    pub is_saved: Option<bool>,
}

/// The results of commands that are not in an answer yet. The answers after a command can still have the
/// state before it.
#[derive(Debug, Default)]
struct Hopes {
    is_playing: Option<bool>,
    volume: Option<u8>,
    is_shuffled: Option<bool>,
    repeat: Option<Repeat>,
    position: Option<(u64, Instant)>,
    /// The track that a command has left.
    left: Option<Uri>,
    device: Option<String>,
}

/// Replaces a value with the expected one until both are the same. Returns whether they are.
fn settle<T: Copy>(value: &mut T, hope: &mut Option<T>, is_same: impl Fn(T, T) -> bool) -> bool {
    match *hope {
        Some(wanted) if !is_same(*value, wanted) => {
            *value = wanted;
            false
        }
        _ => {
            *hope = None;
            true
        }
    }
}

fn uri(playback: Option<&Playback>) -> Option<Uri> {
    playback?.track.as_ref()?.uri.clone()
}

impl Player {
    /// Whether an answer has arrived since the start.
    pub const fn is_known(&self) -> bool {
        self.at.is_some()
    }

    /// Returns the state, or `None` if no device is active.
    pub const fn playback(&self) -> Option<&Playback> {
        self.playback.as_ref()
    }

    pub fn track(&self) -> Option<&Track> {
        self.playback.as_ref()?.track.as_ref()
    }

    pub fn is_playing(&self) -> bool {
        self.playback.as_ref().is_some_and(|own| own.is_playing)
    }

    /// Returns the position in the track in milliseconds.
    pub fn position(&self, now: Instant) -> u64 {
        let (Some(playback), Some(at)) = (&self.playback, self.at) else { return 0 };
        let since = if playback.is_playing { millis(now, at) } else { 0 };
        let position = playback.position.saturating_add(since);
        position.min(playback.track.as_ref().map_or(position, |track| track.length))
    }

    /// Returns the milliseconds until the end of the track, or `None` if nothing plays.
    pub fn rest(&self, now: Instant) -> Option<u64> {
        let length = self.track().filter(|_| self.is_playing())?.length;
        Some(length.saturating_sub(self.position(now)))
    }

    /// Handles an answer. Returns whether it has the results of all commands.
    pub fn receive(&mut self, playback: Option<Playback>, now: Instant) -> bool {
        let old = uri(self.playback.as_ref());
        self.playback = playback;
        self.at = Some(now);
        let mut is_settled = true;
        if let Some(own) = &mut self.playback {
            let Hopes { is_playing, volume, is_shuffled, repeat, position, left, device } =
                &mut self.hopes;
            is_settled &= settle(&mut own.is_playing, is_playing, |one, other| one == other);
            is_settled &= settle(&mut own.is_shuffled, is_shuffled, |one, other| one == other);
            is_settled &= settle(&mut own.repeat, repeat, |one, other| one == other);
            if let Some(own) = &mut own.device.volume {
                is_settled &= settle(own, volume, |one, other| one == other);
            }
            let running = u64::from(own.is_playing);
            let mut wanted = position.map(|(position, at)| position + millis(now, at) * running);
            let is_close = |one: u64, other: u64| one.abs_diff(other) <= CLOSE;
            if settle(&mut own.position, &mut wanted, is_close) {
                *position = None;
            } else {
                is_settled = false;
            }
            let track = own.track.as_ref().and_then(|track| track.uri.clone());
            if left.is_some() && *left == track {
                is_settled = false;
            } else {
                *left = None;
            }
            if device.is_some() && *device != own.device.id {
                is_settled = false;
            } else {
                *device = None;
            }
        } else {
            // A device that starts to play can take a moment.
            is_settled = self.hopes.is_playing != Some(true);
        }
        if uri(self.playback.as_ref()) != old {
            self.is_saved = None;
        }
        is_settled
    }

    /// Accepts the state of Spotify, also if it is not the expected one.
    pub fn give_up(&mut self) {
        self.hopes = Hopes::default();
    }

    /// Shows the result of a command before Spotify confirms it.
    pub fn expect(&mut self, action: &Action, now: Instant) {
        let position = self.position(now);
        let hopes = &mut self.hopes;
        if matches!(action, Action::Play | Action::PlayFrom(..) | Action::PlayTrack(_)) {
            hopes.is_playing = Some(true);
        }
        let Some(own) = &mut self.playback else { return };
        match action {
            Action::Play | Action::Pause => {
                own.is_playing = *action == Action::Play;
                hopes.is_playing = Some(own.is_playing);
                (own.position, self.at) = (position, Some(now));
            }
            Action::PlayFrom(..) | Action::PlayTrack(_) | Action::Next | Action::Previous => {
                let old = own.track.as_ref().and_then(|track| track.uri.clone());
                // The same track can start again.
                let is_same = matches!(action, Action::PlayTrack(new) if old.as_ref() == Some(new));
                hopes.left = old.filter(|_| !is_same);
                hopes.position = None;
            }
            Action::Seek(position) => {
                (own.position, self.at) = (*position, Some(now));
                hopes.position = Some((*position, now));
            }
            Action::Volume(volume) => {
                own.device.volume = Some(*volume);
                hopes.volume = Some(*volume);
            }
            Action::Shuffle(is_on) => {
                own.is_shuffled = *is_on;
                hopes.is_shuffled = Some(*is_on);
            }
            Action::Repeat(repeat) => {
                own.repeat = *repeat;
                hopes.repeat = Some(*repeat);
            }
            Action::Save(uri, _) | Action::Remove(uri, _) => {
                if own.track.as_ref().is_some_and(|track| track.uri.as_ref() == Some(uri)) {
                    self.is_saved = Some(matches!(action, Action::Save(..)));
                }
            }
            Action::Move(device) => hopes.device.clone_from(&device.id),
            Action::Add(..) => {}
        }
    }
}

fn millis(now: Instant, at: Instant) -> u64 {
    u64::try_from(now.duration_since(at).as_millis()).unwrap_or(u64::MAX)
}

/// Returns a time such as `3:07` or `1:02:03`.
pub fn clock(millis: u64) -> String {
    let seconds = millis / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Reads a time such as `90`, `1:30` or `1:02:03`, and returns it in milliseconds.
pub fn read_clock(text: &str) -> Option<u64> {
    let mut seconds = 0_u64;
    for (place, part) in text.trim().split(':').enumerate() {
        let is_number = (1..=5).contains(&part.len()) && part.bytes().all(|c| c.is_ascii_digit());
        let number: u64 = part.parse().ok().filter(|_| is_number && place < 3)?;
        if place > 0 && number > 59 {
            return None;
        }
        seconds = seconds * 60 + number;
    }
    Some(seconds * 1000)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn state(id: &str, position: u64) -> Playback {
        let track = Track {
            uri: Uri::read(&format!("spotify:track:{id}")),
            length: 60_000,
            ..Track::default()
        };
        let mut state =
            Playback { is_playing: true, position, track: Some(track), ..Playback::default() };
        state.device.volume = Some(50);
        state
    }

    fn started(position: u64) -> (Player, Instant) {
        let (mut player, now) = (Player::default(), Instant::now());
        assert!(!player.is_known());
        assert!(player.receive(Some(state("a", position)), now));
        (player, now)
    }

    #[test]
    fn the_position_runs_until_the_end_of_the_track() {
        let (mut player, now) = started(1000);
        let after = |seconds| now + Duration::from_secs(seconds);
        assert_eq!((player.position(after(5)), player.rest(after(5))), (6000, Some(54_000)));
        assert_eq!((player.position(after(500)), player.rest(after(500))), (60_000, Some(0)));
        player.expect(&Action::Pause, after(5));
        assert_eq!((player.position(after(500)), player.rest(after(500))), (6000, None));
        player.expect(&Action::Play, after(500));
        assert_eq!(player.position(after(501)), 7000);
    }

    #[test]
    fn an_old_answer_does_not_undo_a_command() {
        let (mut player, now) = started(1000);
        for action in
            [Action::Pause, Action::Volume(20), Action::Shuffle(true), Action::Repeat(Repeat::All)]
        {
            player.expect(&action, now);
        }
        assert!(!player.receive(Some(state("a", 1100)), now));
        let own = player.playback().unwrap();
        assert_eq!((own.is_playing, own.device.volume, own.is_shuffled), (false, Some(20), true));
        assert_eq!(own.repeat, Repeat::All);

        let mut new = state("a", 1100);
        (new.is_playing, new.is_shuffled, new.repeat) = (false, true, Repeat::All);
        new.device.volume = Some(20);
        assert!(player.receive(Some(new), now));
        // Another device has changed the state after that.
        assert!(player.receive(Some(state("a", 1200)), now));
        assert!(player.is_playing());
    }

    #[test]
    fn a_command_without_an_effect_is_given_up() {
        let (mut player, now) = started(1000);
        player.expect(&Action::Volume(20), now);
        assert!(!player.receive(Some(state("a", 1000)), now));
        player.give_up();
        assert!(player.receive(Some(state("a", 1000)), now));
        assert_eq!(player.playback().unwrap().device.volume, Some(50));
    }

    #[test]
    fn a_new_position_stays_until_spotify_has_it() {
        let (mut player, now) = started(1000);
        player.expect(&Action::Seek(30_000), now);
        let later = now + Duration::from_secs(2);
        assert_eq!(player.position(later), 32_000);
        assert!(!player.receive(Some(state("a", 3000)), later));
        assert_eq!(player.position(later), 32_000);
        assert!(player.receive(Some(state("a", 31_000)), later));
        assert_eq!(player.position(later), 31_000);
    }

    #[test]
    fn the_next_track_can_take_a_moment() {
        let (mut player, now) = started(1000);
        player.is_saved = Some(true);
        player.expect(&Action::Next, now);
        assert!(!player.receive(Some(state("a", 1500)), now));
        assert_eq!(player.is_saved, Some(true));
        assert!(player.receive(Some(state("b", 0)), now));
        assert_eq!(player.is_saved, None);
        assert!(player.receive(None, now) && player.playback().is_none() && player.is_known());
    }

    #[test]
    fn a_new_list_is_settled_with_its_first_track() {
        let (mut player, now) = started(0);
        player.expect(&Action::PlayFrom(Uri::read("spotify:album:l").unwrap(), None), now);
        assert!(!player.receive(Some(state("a", 0)), now));
        assert!(player.receive(Some(state("b", 0)), now));
        player.expect(&Action::PlayTrack(Uri::read("spotify:track:b").unwrap()), now);
        assert!(player.receive(Some(state("b", 0)), now));
    }

    #[test]
    fn a_device_can_take_a_moment_to_start() {
        let (mut player, now) = (Player::default(), Instant::now());
        player.receive(None, now);
        player.expect(&Action::Play, now);
        assert!(!player.receive(None, now));
        assert!(player.receive(Some(state("a", 0)), now) && player.is_playing());
    }

    #[test]
    fn a_time_comes_back_from_its_text() {
        for (millis, text) in [(0, "0:00"), (67_900, "1:07"), (3_723_000, "1:02:03")] {
            assert_eq!(clock(millis), text);
            assert_eq!(read_clock(text), Some(millis / 1000 * 1000));
        }
        assert_eq!(read_clock(" 90 "), Some(90_000));
        for wrong in ["", ":", "1:", "-1", "1:60", "1:2:3:4", "a", "999999", "1.5"] {
            assert_eq!(read_clock(wrong), None, "{wrong}");
        }
    }
}
