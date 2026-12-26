//! The requests to the Web API of Spotify.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::time::Duration;

use serde_json::{Value, json};
use text_editor_interface::http::{Limits, Request, Response, Url, send};
use text_editor_interface::{Calls, Secret};
use tokio::time::Instant;

use crate::account::Account;
use crate::model::{self, Device, Found, Page, Playback, Playlist, Repeat, Track};
use crate::uri::{Kind, Uri};

/// The time for one exchange with a server.
const TIME: Duration = Duration::from_secs(15);
const LARGEST_ANSWER: usize = 4 * 1024 * 1024;
const LARGEST_PICTURE: usize = 2 * 1024 * 1024;
/// The pause after an answer that does not name one.
const PAUSE: u64 = 5;
/// The longest pause that has a meaning, in seconds.
const LONGEST_PAUSE: u64 = 7 * 24 * 60 * 60;
/// The number of playlists and of tracks in one answer.
const PLAYLISTS: usize = 50;
const TRACKS: usize = 50;
/// The number of results of each kind, of which the Web API allows 10.
const RESULTS: usize = 8;
/// The maximum length of the text for a search.
const LONGEST_SEARCH: usize = 250;
/// The ends of the names of the servers for pictures.
const PICTURES: [&str; 2] = [".scdn.co", ".spotifycdn.com"];

/// The servers of Spotify.
#[derive(Clone, Debug)]
pub struct Servers {
    /// The server for the sign-in and the tokens.
    pub accounts: Url,
    /// The Web API, with its version at the end of the path.
    pub api: Url,
}

impl Servers {
    /// Returns the servers of Spotify itself.
    pub fn official() -> Result<Self, String> {
        Self::new("https://accounts.spotify.com", "https://api.spotify.com/v1")
    }

    pub fn new(accounts: &str, api: &str) -> Result<Self, String> {
        let read = |address: &str| Url::parse(address).map_err(|error| error.to_string());
        Ok(Self { accounts: read(accounts)?, api: read(api)? })
    }

    /// Whether a picture can come from this address. An answer names it, so the connection goes only
    /// to a server of Spotify.
    fn has_picture(&self, address: &Url) -> bool {
        let is_known = |host: &str| PICTURES.iter().any(|end| host.ends_with(end));
        address.origin() == self.api.origin()
            || (address.scheme() == "https" && address.host_str().is_some_and(is_known))
    }
}

/// The parts of the Web API. A quota can end for one of them, while the others continue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Area {
    State,
    Queue,
    Devices,
    Commands,
    Playlists,
    Tracks,
    Library,
    Search,
    Tokens,
}

/// The reason why a request failed. Its text is for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    SignedOut,
    /// The user or Spotify has ended the permission.
    Ended,
    WrongClient,
    NoDevice,
    NoPremium,
    /// The account cannot use the app.
    WrongAccount,
    /// The player refuses a command.
    Refused,
    TooMany {
        seconds: u64,
        is_quota: bool,
    },
    Missing,
    Offline(String),
    /// Spotify answers with an error of its own.
    Broken(u16),
    Other(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SignedOut => f.write_str("Sign in to Spotify first with M-x spotify"),
            Self::Ended => {
                f.write_str("The sign-in to Spotify has ended. M-x spotify signs you in again")
            }
            Self::WrongClient => {
                f.write_str("Spotify does not accept the client ID. M-x spotify can change it")
            }
            Self::NoDevice => f.write_str("No device is active. Start Spotify on one of yours"),
            Self::NoPremium => {
                f.write_str("Spotify accepts commands only from an account with Premium")
            }
            Self::WrongAccount => f.write_str(
                "Spotify refuses this account. The owner of the app needs Premium, and any other \
                 user must be in the list of its users",
            ),
            Self::Refused => f.write_str(
                "Spotify refused the command. It needs Premium, and some tracks and devices do not \
                 allow it",
            ),
            Self::TooMany { seconds, is_quota } => {
                let reason = if *is_quota {
                    "The quota of your app is used up"
                } else {
                    "Too many requests"
                };
                write!(f, "{reason}. Spotify accepts the next one in {}", span(*seconds))
            }
            Self::Missing => f.write_str("Spotify does not share this with other programs"),
            Self::Offline(reason) => write!(f, "No connection to Spotify. {reason}"),
            Self::Broken(code) => write!(f, "Spotify does not work at the moment (error {code})"),
            Self::Other(reason) => f.write_str(reason),
        }
    }
}

/// Returns a time in the largest unit that fits, such as `3 minutes`.
fn span(seconds: u64) -> String {
    let (count, unit) = match seconds {
        0..120 => (seconds.max(1), "second"),
        120..7200 => (seconds.div_ceil(60), "minute"),
        _ => (seconds.div_ceil(3600), "hour"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// A command for the player or the library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Play,
    Pause,
    /// Plays a playlist or an album, from a place that counts from 0.
    PlayFrom(Uri, Option<usize>),
    PlayTrack(Uri),
    Next,
    Previous,
    /// Moves to a position in milliseconds.
    Seek(u64),
    Volume(u8),
    Shuffle(bool),
    Repeat(Repeat),
    /// Adds a track with this title to the queue.
    Add(Uri, String),
    /// Continues on another device.
    Move(Device),
    Save(Uri, String),
    Remove(Uri, String),
}

/// The Web API with the account of the user.
#[derive(Debug)]
pub struct Api {
    pub calls: Calls,
    pub servers: Servers,
    pub account: Account,
    /// The ends of the pauses that Spotify requires. The one without an area is for all requests.
    pauses: RefCell<HashMap<Option<Area>, (Instant, bool)>>,
}

type Query<'a> = &'a [(&'a str, &'a str)];

impl Api {
    pub fn new(calls: Calls, servers: Servers) -> Self {
        Self { calls, servers, account: Account::default(), pauses: RefCell::default() }
    }

    /// Returns the state of the player, or `None` if no device is active.
    pub async fn playback(&self) -> Result<Option<Playback>, Failure> {
        let query = [("additional_types", "track,episode")];
        let body = self.get(Area::State, "me/player", &query).await?;
        // Without a device, the answer lacks a body.
        if body.is_empty() { Ok(None) } else { read(model::playback(&body)).map(Some) }
    }

    pub async fn queue(&self) -> Result<Vec<Track>, Failure> {
        read(model::queue(&self.get(Area::Queue, "me/player/queue", &[]).await?))
    }

    pub async fn devices(&self) -> Result<Vec<Device>, Failure> {
        read(model::devices(&self.get(Area::Devices, "me/player/devices", &[]).await?))
    }

    /// Whether a track is in the library.
    pub async fn is_saved(&self, uri: &Uri) -> Result<bool, Failure> {
        let query = [("uris", &*uri.to_string())];
        let body = self.get(Area::Library, "me/library/contains", &query).await?;
        Ok(read(model::saved(&body))?.first() == Some(&true))
    }

    /// Returns the playlists from a place on.
    pub async fn playlists(&self, start: usize) -> Result<Page<Playlist>, Failure> {
        let query = [("limit", &*PLAYLISTS.to_string()), ("offset", &start.to_string())];
        read(model::playlists(&self.get(Area::Playlists, "me/playlists", &query).await?))
    }

    /// Returns the tracks of a playlist or an album from a place on.
    pub async fn tracks(&self, list: &Uri, start: usize) -> Result<Page<Track>, Failure> {
        let (limit, start) = (TRACKS.to_string(), start.to_string());
        let id = list.id();
        if list.kind == Kind::Album {
            let query = [("limit", &*limit), ("offset", &start)];
            let body = self.get(Area::Tracks, &format!("albums/{id}/tracks"), &query).await?;
            return read(model::album_tracks(&body));
        }
        let query = [("limit", &*limit), ("offset", &start), ("additional_types", "track,episode")];
        let body = self.get(Area::Tracks, &format!("playlists/{id}/items"), &query).await?;
        read(model::playlist_tracks(&body))
    }

    pub async fn search(&self, text: &str) -> Result<Found, Failure> {
        let text: String = text.chars().take(LONGEST_SEARCH).collect();
        let limit = RESULTS.to_string();
        let query = [("q", &*text), ("type", "track,album,playlist"), ("limit", &limit)];
        read(model::found(&self.get(Area::Search, "search", &query).await?))
    }

    /// Returns the bytes of a picture. Its server gets nothing about the account.
    pub async fn picture(&self, address: &str) -> Option<Vec<u8>> {
        let address = Url::parse(address).ok().filter(|own| self.servers.has_picture(own))?;
        let limits = Limits { time: TIME, body: LARGEST_PICTURE };
        let answer = send(&self.calls, &Request::new("GET", address), limits).await.ok()?;
        answer.is_success().then_some(answer.body)
    }

    /// Runs a command on the active device, or on another one.
    pub async fn act(&self, action: &Action, device: Option<&str>) -> Result<(), Failure> {
        let (area, method, path, value, body) = match action {
            Action::Play => (Area::Commands, "PUT", "play", None, None),
            Action::Pause => (Area::Commands, "PUT", "pause", None, None),
            Action::PlayFrom(list, place) => {
                let mut body = json!({"context_uri": list.to_string()});
                if let Some(place) = place {
                    body["offset"] = json!({"position": place});
                }
                (Area::Commands, "PUT", "play", None, Some(body))
            }
            Action::PlayTrack(track) => {
                (Area::Commands, "PUT", "play", None, Some(json!({"uris": [track.to_string()]})))
            }
            Action::Next => (Area::Commands, "POST", "next", None, None),
            Action::Previous => (Area::Commands, "POST", "previous", None, None),
            Action::Seek(position) => {
                (Area::Commands, "PUT", "seek", Some(("position_ms", position.to_string())), None)
            }
            Action::Volume(volume) => {
                let value = Some(("volume_percent", volume.to_string()));
                (Area::Commands, "PUT", "volume", value, None)
            }
            Action::Shuffle(is_on) => {
                (Area::Commands, "PUT", "shuffle", Some(("state", is_on.to_string())), None)
            }
            Action::Repeat(repeat) => {
                (Area::Commands, "PUT", "repeat", Some(("state", repeat.name().into())), None)
            }
            Action::Add(track, _) => {
                (Area::Commands, "POST", "queue", Some(("uri", track.to_string())), None)
            }
            Action::Move(device) => {
                (Area::Commands, "PUT", "", None, Some(json!({"device_ids": [device.id]})))
            }
            Action::Save(track, _) => {
                (Area::Library, "PUT", "", Some(("uris", track.to_string())), None)
            }
            Action::Remove(track, _) => {
                (Area::Library, "DELETE", "", Some(("uris", track.to_string())), None)
            }
        };
        let path = match (area, path) {
            (Area::Library, _) => "me/library".to_owned(),
            (_, "") => "me/player".to_owned(),
            (_, path) => format!("me/player/{path}"),
        };
        let mut query = Vec::new();
        if let Some((name, value)) = &value {
            query.push((*name, value.as_str()));
        }
        if let Some(device) = device {
            query.push(("device_id", device));
        }
        self.request(area, method, &path, &query, body.as_ref()).await.map(drop)
    }

    async fn get(&self, area: Area, path: &str, query: Query<'_>) -> Result<Vec<u8>, Failure> {
        self.request(area, "GET", path, query, None).await
    }

    /// Sends a request with the token of the user, and returns the body of the answer.
    async fn request(
        &self,
        area: Area,
        method: &str,
        path: &str,
        query: Query<'_>,
        body: Option<&Value>,
    ) -> Result<Vec<u8>, Failure> {
        self.check_pause(area)?;
        let mut url = self.servers.api.clone();
        if let Ok(mut parts) = url.path_segments_mut() {
            parts.pop_if_empty().extend(path.split('/'));
        }
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut request = Request::new(method, url).header("Accept", "application/json");
        if let Some(body) = body {
            request = request.header("Content-Type", "application/json").body(body.to_string());
        }
        let mut token = self.account.token().await?;
        let signed =
            |token: &Secret| request.clone().header("Authorization", format!("Bearer {}", token.0));
        let mut answer = self.exchange(area, &signed(&token)).await?;
        // The clock of this computer can stop for a time, or Spotify ends a token early.
        if answer.code == 401 {
            self.account.forget_token(&token);
            token = self.account.token().await?;
            answer = self.exchange(area, &signed(&token)).await?;
        }
        failure(area, &answer).map_or(Ok(answer.body), Err)
    }

    /// Sends a request without a check of its answer, except for the pauses.
    pub async fn exchange(&self, area: Area, request: &Request) -> Result<Response, Failure> {
        self.check_pause(area)?;
        let limits = Limits { time: TIME, body: LARGEST_ANSWER };
        let answer = send(&self.calls, request, limits).await.map_err(Failure::Offline)?;
        if answer.code == 429 {
            let pause = answer.header("retry-after").and_then(|text| text.trim().parse().ok());
            let seconds = pause.unwrap_or(PAUSE).clamp(1, LONGEST_PAUSE);
            let is_quota = model::reason(&answer.body).code == "QUOTA_EXCEEDED";
            let end = Instant::now() + Duration::from_secs(seconds);
            // A quota is for a part of the Web API, and the limit for a short time is for all of it.
            self.pauses.borrow_mut().insert(is_quota.then_some(area), (end, is_quota));
            return Err(Failure::TooMany { seconds, is_quota });
        }
        Ok(answer)
    }

    /// Returns an error during a pause that Spotify requires. No request goes out then.
    fn check_pause(&self, area: Area) -> Result<(), Failure> {
        let mut pauses = self.pauses.borrow_mut();
        let now = Instant::now();
        pauses.retain(|_, (end, _)| *end > now);
        let pause = [None, Some(area)].iter().filter_map(|key| pauses.get(key)).max();
        let failure = |(end, is_quota): &(Instant, bool)| {
            let left = end.duration_since(now);
            let seconds = left.as_secs() + u64::from(left.subsec_nanos() > 0);
            Failure::TooMany { seconds, is_quota: *is_quota }
        };
        pause.map_or(Ok(()), |pause| Err(failure(pause)))
    }
}

fn read<T>(answer: Result<T, String>) -> Result<T, Failure> {
    answer.map_err(Failure::Other)
}

/// Returns the reason why an answer is an error. The code of the answer and its word for programs
/// decide, because the message can change.
fn failure(area: Area, answer: &Response) -> Option<Failure> {
    if answer.is_success() {
        return None;
    }
    let model::Reason { code, message } = model::reason(&answer.body);
    let is_player = matches!(area, Area::Commands | Area::Queue | Area::State);
    Some(match (answer.code, code.as_str()) {
        (_, "NO_ACTIVE_DEVICE") => Failure::NoDevice,
        (_, "PREMIUM_REQUIRED") => Failure::NoPremium,
        (401, _) => Failure::Other("Spotify does not accept the sign-in (error 401)".into()),
        (403, _) if area == Area::Commands => Failure::Refused,
        (403, _) => Failure::WrongAccount,
        (404, _) if is_player => Failure::NoDevice,
        (404, _) => Failure::Missing,
        (500.., _) => Failure::Broken(answer.code),
        (code, _) if message.is_empty() => {
            Failure::Other(format!("Spotify answered with the error {code}"))
        }
        (code, _) => Failure::Other(format!("Spotify answered with the error {code}: {message}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(code: u16, reason: &str) -> Response {
        let body = json!({"error": {"status": code, "message": "text", "reason": reason}});
        Response { code, body: body.to_string().into(), ..Response::default() }
    }

    #[test]
    fn each_error_has_its_own_reason() {
        let commands = |code, reason| failure(Area::Commands, &answer(code, reason));
        assert_eq!(commands(204, ""), None);
        assert_eq!(commands(404, "NO_ACTIVE_DEVICE"), Some(Failure::NoDevice));
        assert_eq!(commands(404, ""), Some(Failure::NoDevice));
        assert_eq!(commands(403, "PREMIUM_REQUIRED"), Some(Failure::NoPremium));
        assert_eq!(commands(403, "UNKNOWN"), Some(Failure::Refused));
        assert_eq!(commands(502, ""), Some(Failure::Broken(502)));
        let text = "Spotify answered with the error 400: text";
        assert_eq!(commands(400, ""), Some(Failure::Other(text.into())));
        let tracks = |code| failure(Area::Tracks, &answer(code, ""));
        assert_eq!(tracks(404), Some(Failure::Missing));
        assert_eq!(tracks(403), Some(Failure::WrongAccount));
    }

    #[test]
    fn a_pause_is_in_words() {
        for (seconds, text) in [
            (0, "1 second"),
            (30, "30 seconds"),
            (119, "119 seconds"),
            (121, "3 minutes"),
            (7200, "2 hours"),
        ] {
            assert_eq!(span(seconds), text);
        }
    }

    #[test]
    fn a_picture_comes_only_from_a_server_of_spotify() {
        let servers = Servers::official().unwrap();
        let has = |address: &str| servers.has_picture(&Url::parse(address).unwrap());
        assert!(has("https://i.scdn.co/image/a"));
        assert!(has("https://image-cdn-ak.spotifycdn.com/image/a"));
        for wrong in [
            "http://i.scdn.co/image/a",
            "https://scdn.co.example/a",
            "https://127.0.0.1/a",
            "https://xscdn.co/a",
        ] {
            assert!(!has(wrong), "{wrong}");
        }
    }
}
