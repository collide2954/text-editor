//! The view with the player, the next tracks and the playlists.

use text_editor_interface::text::{cut, length};
use text_editor_interface::{Line, PictureId, Piece, Strip, Tone, View, cell};
use tokio::time::Instant;

use super::{Columns, GAP, INDENT, Item, NOW, NOW_KEYS, head, problem, right, text};
use crate::logo;
use crate::model::{Playback, Playlist, Repeat, Track};
use crate::player::{Player, clock};

/// The number of the next tracks in the view.
const QUEUE: usize = 6;
/// The maximum width of the bar in cells.
const WIDEST_BAR: usize = 60;
/// The smallest width for a picture beside the track.
const NARROWEST: usize = 60;

/// The playlists that are loaded.
#[derive(Debug, Default)]
pub struct Shelf {
    pub playlists: Vec<Playlist>,
    /// The number of entries in the answers, also of those without a playlist.
    pub read: usize,
    /// Whether Spotify has more of them, or `None` before the first answer.
    pub has_more: Option<bool>,
    pub problem: Option<String>,
}

/// The content of the view.
#[derive(Debug)]
pub struct Now<'a> {
    pub player: &'a Player,
    pub shelf: &'a Shelf,
    /// The area of the picture in cells, and the picture as soon as the editor has it.
    pub cover: Option<([usize; 2], Option<PictureId>)>,
    pub problem: Option<String>,
    pub time: Instant,
}

impl Now<'_> {
    pub fn view(&self, width: usize) -> View {
        let mut lines = head(&NOW_KEYS, width);
        lines.extend(logo::lines(INDENT));
        if let Some(reason) = &self.problem {
            lines.extend([problem(reason, width), Line::default()]);
        }
        lines.extend(self.track(width));
        lines.push(Line::default());
        lines.extend(self.queue(width));
        lines.extend(self.playlists(width));
        View {
            id: NOW,
            name: "*spotify*".into(),
            kind: "spotify".into(),
            status: self.status().into(),
            is_unfinished: false,
            lines,
            input: None,
        }
    }

    fn status(&self) -> &'static str {
        match self.player.playback() {
            _ if self.problem.is_some() => "not up to date",
            Some(playback) if playback.is_playing => "playing",
            Some(_) => "paused",
            None if self.player.is_known() => "no device",
            None => "loading",
        }
    }

    /// Returns the lines with the track and its picture.
    fn track(&self, width: usize) -> Vec<Line> {
        let Some(playback) = self.player.playback() else {
            let hint = if self.player.is_known() {
                "No device is active. SPC or a playlist starts one of yours"
            } else if self.problem.is_some() {
                return Vec::new();
            } else {
                "Loading"
            };
            return vec![text(INDENT, hint, Tone::Quiet)];
        };
        let cover = self.cover.filter(|_| width >= NARROWEST);
        let start = cover.map_or(INDENT, |([width, _], _)| INDENT + width + GAP);
        let space = width.saturating_sub(start + INDENT);
        let unknown = Track { title: "Advertisement".into(), ..Track::default() };
        let track = playback.track.as_ref().unwrap_or(&unknown);
        let short = |text: &str, tone| vec![Piece::new(start, cut(text, space), tone)];
        let mut rows = vec![
            short(&track.title, Tone::Head),
            short(&track.artists, Tone::Plain),
            short(&track.album, Tone::Quiet),
            self.progress(track, start, space),
            device(playback, start, space),
            self.settings(playback, start, space),
        ];
        let height = cover.map_or(0, |([_, height], _)| height);
        rows.resize(rows.len().max(height), Vec::new());
        let line = |(row, mut pieces): (usize, Vec<Piece>)| {
            pieces.retain(|piece| !piece.text.is_empty());
            let strip = cover.and_then(|([width, height], picture)| {
                let [width, height, row] = [width, height, row].map(cell);
                let picture = picture.filter(|_| row < height)?;
                Some(Strip { picture, cell: cell(INDENT), width, height, row })
            });
            Line { pieces, item: Some(Item::Present.number()), strip }
        };
        rows.into_iter().enumerate().map(line).collect()
    }

    fn progress(&self, track: &Track, start: usize, space: usize) -> Vec<Piece> {
        if track.length == 0 {
            return Vec::new();
        }
        let position = self.player.position(self.time);
        let (now, all) = (clock(position), clock(track.length));
        // The bar does not move when the position gets another digit.
        let first = start + length(&all) + GAP;
        let bar = space.saturating_sub(2 * (length(&all) + GAP)).min(WIDEST_BAR);
        let part = u64::try_from(bar).unwrap_or_default() * position / track.length;
        let done = usize::try_from(part).unwrap_or(bar).min(bar);
        vec![
            right(start + length(&all), &now, Tone::Plain),
            Piece::new(first, "\u{2501}".repeat(done), Tone::Plain),
            Piece::new(first + done, "\u{2500}".repeat(bar - done), Tone::Quiet),
            Piece::new(first + bar + GAP, all, Tone::Quiet),
        ]
    }

    fn settings(&self, playback: &Playback, start: usize, space: usize) -> Vec<Piece> {
        let volume = playback.device.volume.map(|volume| format!("{volume}%"));
        let repeat = match playback.repeat {
            Repeat::Off => "off",
            Repeat::All => "all",
            Repeat::Track => "track",
        };
        let is_saved = self.player.is_saved.map(|is_saved| if is_saved { "yes" } else { "no" });
        let values = [
            ("Volume", volume.as_deref()),
            ("Shuffle", Some(if playback.is_shuffled { "on" } else { "off" })),
            ("Repeat", Some(repeat)),
            ("Saved", is_saved),
        ];
        let (mut pieces, mut next) = (Vec::new(), start);
        for (name, value) in values.iter().filter_map(|(name, value)| Some((name, (*value)?))) {
            let end = next + length(name) + 1 + length(value);
            if end > start + space {
                break;
            }
            pieces.push(Piece::new(next, *name, Tone::Quiet));
            pieces.push(Piece::new(next + length(name) + 1, value, Tone::Plain));
            next = end + GAP;
        }
        pieces
    }

    fn queue(&self, width: usize) -> Vec<Line> {
        let queue = &self.player.queue;
        if queue.is_empty() || self.player.playback().is_none() {
            return Vec::new();
        }
        let columns = Columns::new(INDENT, &[3, 2], width);
        let mut lines = vec![text(INDENT, "Next", Tone::Quiet)];
        lines.extend(queue.iter().take(QUEUE).enumerate().map(|(index, track)| Line {
            pieces: columns.row(
                &[(&track.title, Tone::Plain), (&track.artists, Tone::Quiet)],
                &clock(track.length),
            ),
            item: Some(Item::Queued(index).number()),
            strip: None,
        }));
        lines.push(Line::default());
        lines
    }

    fn playlists(&self, width: usize) -> Vec<Line> {
        let Shelf { playlists, has_more, problem: reason, .. } = self.shelf;
        let columns = Columns::new(INDENT, &[3, 2], width);
        let heads = [("Playlist", Tone::Quiet), ("Owner", Tone::Quiet)];
        let mut lines = vec![Line { pieces: columns.row(&heads, "Tracks"), ..Line::default() }];
        lines.extend(playlists.iter().enumerate().map(|(index, playlist)| Line {
            pieces: columns.row(
                &[(&playlist.name, Tone::Plain), (&playlist.owner, Tone::Quiet)],
                &playlist.count.map_or_default(|count| count.to_string()),
            ),
            item: Some(Item::Playlist(index).number()),
            strip: None,
        }));
        match (reason, has_more) {
            (Some(reason), _) => lines.push(problem(reason, width)),
            (None, None | Some(true)) => lines.push(text(INDENT, "Loading", Tone::Quiet)),
            (None, Some(false)) if playlists.is_empty() => {
                lines.push(text(INDENT, "This account does not have a playlist", Tone::Quiet));
            }
            (None, Some(false)) => {}
        }
        lines
    }
}

fn device(playback: &Playback, start: usize, space: usize) -> Vec<Piece> {
    let state = if playback.is_playing { "Playing on" } else { "Paused on" };
    let name = start + length(state) + 1;
    let space = space.saturating_sub(length(state) + 1);
    vec![
        Piece::new(start, state, Tone::Quiet),
        Piece::new(name, cut(&playback.device.name, space), Tone::Plain),
    ]
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::logo::LOGO;
    use crate::model::Device;
    use crate::uri::Uri;
    use crate::view::tests::below_logo;

    fn track(title: &str, artists: &str) -> Track {
        let (title, artists, album) = (title.into(), artists.into(), "Album".into());
        Track { title, artists, album, length: 200_000, ..Track::default() }
    }

    fn playback() -> Playback {
        let device = Device { name: "Kitchen".into(), volume: Some(45), ..Device::default() };
        let track = Some(track("One", "Ann, Ben"));
        Playback { device, is_playing: true, position: 50_000, track, ..Playback::default() }
    }

    fn lines(player: &Player, shelf: &Shelf, now: Instant, width: usize) -> Vec<String> {
        below_logo(&Now { player, shelf, cover: None, problem: None, time: now }.view(width))
    }

    #[test]
    fn the_view_shows_the_track_the_queue_and_the_playlists() {
        let (mut player, now) = (Player::default(), Instant::now());
        player.receive(Some(playback()), now);
        player.queue = vec![track("Two", "Cara")];
        player.is_saved = Some(true);
        let playlist = |name: &str, count| Playlist {
            uri: Uri::read("spotify:playlist:a").unwrap(),
            name: name.into(),
            owner: "ada".into(),
            count,
        };
        let playlists = vec![playlist("Morning", Some(12)), playlist("Evening", None)];
        let shelf = Shelf { playlists, has_more: Some(false), ..Shelf::default() };
        let later = now + Duration::from_secs(50);
        // The position is the middle of the track.
        let bar = format!("  1:40  {}{}  3:20", "\u{2501}".repeat(22), "\u{2500}".repeat(22));
        assert_eq!(
            lines(&player, &shelf, later, 60),
            [
                "  One",
                "  Ann, Ben",
                "  Album",
                &bar,
                "  Playing on Kitchen",
                "  Volume 45%  Shuffle off  Repeat off  Saved yes",
                "",
                "  Next",
                "  Two                         Cara                    3:20",
                "",
                "  Playlist                    Owner                 Tracks",
                "  Morning                     ada                       12",
                "  Evening                     ada",
            ]
        );
    }

    #[test]
    fn a_view_without_a_device_says_what_to_do() {
        let (mut player, now, shelf) = (Player::default(), Instant::now(), Shelf::default());
        assert_eq!(lines(&player, &shelf, now, 80)[0], "  Loading");
        player.receive(None, now);
        let line = "  No device is active. SPC or a playlist starts one of yours";
        assert_eq!(lines(&player, &shelf, now, 80)[0], line);
        let problem = Some("No connection".to_owned());
        let view = Now { player: &player, shelf: &shelf, cover: None, problem, time: now }.view(80);
        assert_eq!(
            (below_logo(&view)[0].as_str(), &*view.status),
            ("  No connection", "not up to date")
        );
    }

    #[test]
    fn a_picture_is_beside_the_track_in_a_wide_window() {
        let (mut player, now, shelf) = (Player::default(), Instant::now(), Shelf::default());
        player.receive(Some(playback()), now);
        let cover = Some(([15, 6], Some(PictureId(3))));
        let view = |width| {
            Now { player: &player, shelf: &shelf, cover, problem: None, time: now }.view(width)
        };
        let strips = |view: &View| -> Vec<_> {
            let strips = view.lines.iter().filter_map(|line| line.strip);
            strips.filter(|strip| strip.picture != LOGO).map(|strip| strip.row).collect()
        };
        assert_eq!(strips(&view(80)), [0, 1, 2, 3, 4, 5]);
        assert_eq!(below_logo(&view(80))[0], format!("{}One", " ".repeat(19)));
        assert_eq!(strips(&view(50)), [0_u16; 0]);
    }

    #[test]
    fn a_narrow_window_cuts_the_texts() {
        let (mut player, now) = (Player::default(), Instant::now());
        let mut state = playback();
        let long = "A long title ".repeat(20);
        state.track = Some(track(&long, &long));
        player.receive(Some(state), now);
        player.queue = vec![track(&long, &long)];
        for width in [0, 1, 20, 40, 60, 100] {
            for line in lines(&player, &Shelf::default(), now, width) {
                assert!(length(&line) <= width.max(40), "{width}: {line}");
            }
        }
    }
}
