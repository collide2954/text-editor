//! The answers of the Web API. They come from the internet, so each name is one plain line, and each
//! value has a limit.

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use text_editor_interface::text::{cut, plain_name};

use crate::uri::Uri;

/// The maximum width of a name in cells. A view shows less of it.
const LONGEST: usize = 300;
const DAMAGED: &str = "The answer of Spotify is damaged";

/// The order in which the player repeats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    /// The playlist or the album.
    All,
    Track,
}

impl Repeat {
    /// Returns the name in the Web API.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::All => "context",
            Self::Track => "track",
        }
    }

    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::Track,
            Self::Track => Self::Off,
        }
    }

    fn read(name: &str) -> Self {
        let all = [Self::Off, Self::All, Self::Track];
        all.into_iter().find(|own| own.name() == name).unwrap_or_default()
    }
}

/// A picture of an album.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cover {
    pub address: String,
    pub size: [u32; 2],
}

/// A track or an episode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Track {
    /// The address, or `None` for a file on one device.
    pub uri: Option<Uri>,
    pub title: String,
    pub artists: String,
    /// The name of the album or of the podcast.
    pub album: String,
    pub album_uri: Option<Uri>,
    /// The length in milliseconds.
    pub length: u64,
    pub covers: Vec<Cover>,
}

/// A device with the Spotify app.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Device {
    pub id: Option<String>,
    pub name: String,
    /// The kind, such as `Computer`.
    pub kind: String,
    pub is_active: bool,
    /// Whether the device accepts no command from the Web API.
    pub is_restricted: bool,
    /// The volume in percent, or `None` if the device does not report it.
    pub volume: Option<u8>,
    /// Whether the Web API can change the volume.
    pub has_volume: bool,
}

/// The state of the player.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Playback {
    pub device: Device,
    pub is_playing: bool,
    /// The position in the track in milliseconds.
    pub position: u64,
    /// The track, or `None` during an advertisement.
    pub track: Option<Track>,
    pub is_shuffled: bool,
    pub repeat: Repeat,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playlist {
    pub uri: Uri,
    pub name: String,
    pub owner: String,
    /// The number of its tracks, if Spotify reports it.
    pub count: Option<u64>,
}

/// A part of a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page<T> {
    /// The entries. One that cannot be shown is `None`, so the others keep their places.
    pub entries: Vec<Option<T>>,
    pub has_more: bool,
}

/// The things that a search has found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub tracks: Vec<Track>,
    /// The albums with their artists.
    pub albums: Vec<(Uri, String, String)>,
    pub playlists: Vec<Playlist>,
}

fn shown(text: Option<String>) -> String {
    cut(plain_name(&text.unwrap_or_default()).trim(), LONGEST)
}

fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    serde_json::from_slice(body).map_err(|_| DAMAGED.to_owned())
}

/// Reads an entry of a list, or returns `None` if it has another form.
fn entry<T: DeserializeOwned>(value: Value) -> Option<T> {
    serde_json::from_value(value).ok()
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Names {
    name: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ImageForm {
    url: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
}

/// An album, or the show of an episode.
#[derive(Default, Deserialize)]
#[serde(default)]
struct AlbumForm {
    uri: Option<String>,
    name: Option<String>,
    artists: Option<Vec<Names>>,
    images: Option<Vec<ImageForm>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct TrackForm {
    uri: Option<String>,
    name: Option<String>,
    artists: Option<Vec<Names>>,
    album: Option<AlbumForm>,
    show: Option<AlbumForm>,
    images: Option<Vec<ImageForm>>,
    duration_ms: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct DeviceForm {
    id: Option<String>,
    name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    is_active: Option<bool>,
    is_restricted: Option<bool>,
    volume_percent: Option<u64>,
    supports_volume: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct PlaybackForm {
    device: Option<DeviceForm>,
    is_playing: Option<bool>,
    progress_ms: Option<u64>,
    item: Option<TrackForm>,
    shuffle_state: Option<bool>,
    repeat_state: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Count {
    total: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct PlaylistForm {
    uri: Option<String>,
    name: Option<String>,
    owner: Option<OwnerForm>,
    items: Option<Count>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct OwnerForm {
    display_name: Option<String>,
    id: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct PageForm {
    items: Vec<Value>,
    next: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ItemForm {
    item: Option<TrackForm>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct FoundForm {
    tracks: PageForm,
    albums: PageForm,
    playlists: PageForm,
}

fn names(artists: Option<Vec<Names>>) -> String {
    let names = artists
        .unwrap_or_default()
        .into_iter()
        .map(|own| shown(own.name))
        .filter(|name| !name.is_empty());
    cut(&names.collect::<Vec<_>>().join(", "), LONGEST)
}

fn uri(text: Option<String>) -> Option<Uri> {
    Uri::read(&text?)
}

fn covers(images: Option<Vec<ImageForm>>) -> Vec<Cover> {
    let cover = |image: ImageForm| {
        let size = [image.width.unwrap_or_default(), image.height.unwrap_or_default()];
        Some(Cover { address: image.url?, size })
    };
    images.unwrap_or_default().into_iter().filter_map(cover).collect()
}

impl From<TrackForm> for Track {
    fn from(form: TrackForm) -> Self {
        let album = form.album.or(form.show).unwrap_or_default();
        Self {
            uri: uri(form.uri),
            title: shown(form.name),
            artists: names(form.artists),
            album: shown(album.name),
            album_uri: uri(album.uri),
            length: form.duration_ms.unwrap_or_default(),
            covers: covers(form.images.or(album.images)),
        }
    }
}

impl From<DeviceForm> for Device {
    fn from(form: DeviceForm) -> Self {
        let volume = form.volume_percent.map(|volume| volume.min(100));
        Self {
            id: form.id,
            name: shown(form.name),
            kind: shown(form.kind),
            is_active: form.is_active == Some(true),
            is_restricted: form.is_restricted == Some(true),
            volume: volume.and_then(|volume| u8::try_from(volume).ok()),
            has_volume: form.supports_volume.unwrap_or(true),
        }
    }
}

/// Reads the state of the player.
pub fn playback(body: &[u8]) -> Result<Playback, String> {
    let form: PlaybackForm = read(body)?;
    Ok(Playback {
        device: form.device.unwrap_or_default().into(),
        is_playing: form.is_playing == Some(true),
        position: form.progress_ms.unwrap_or_default(),
        track: form.item.map(Track::from),
        is_shuffled: form.shuffle_state == Some(true),
        repeat: form.repeat_state.map_or_default(|name| Repeat::read(&name)),
    })
}

/// Reads the next tracks.
pub fn queue(body: &[u8]) -> Result<Vec<Track>, String> {
    #[derive(Deserialize)]
    struct Queue {
        #[serde(default)]
        queue: Vec<Value>,
    }
    let queue = read::<Queue>(body)?.queue.into_iter();
    Ok(queue.filter_map(entry::<TrackForm>).map(Track::from).collect())
}

/// Reads the devices that accept commands.
pub fn devices(body: &[u8]) -> Result<Vec<Device>, String> {
    #[derive(Deserialize)]
    struct Devices {
        #[serde(default)]
        devices: Vec<Value>,
    }
    let devices = read::<Devices>(body)?.devices.into_iter();
    let devices = devices.filter_map(entry::<DeviceForm>).map(Device::from);
    Ok(devices.filter(|device| device.id.is_some() && !device.is_restricted).collect())
}

/// Reads whether each thing is in the library.
pub fn saved(body: &[u8]) -> Result<Vec<bool>, String> {
    read(body)
}

fn page<T>(form: PageForm, each: impl Fn(Value) -> Option<T>) -> Page<T> {
    Page { entries: form.items.into_iter().map(each).collect(), has_more: form.next.is_some() }
}

fn playlist(value: Value) -> Option<Playlist> {
    let form: PlaylistForm = entry(value)?;
    let owner = form.owner.unwrap_or_default();
    Some(Playlist {
        uri: uri(form.uri)?,
        name: shown(form.name),
        owner: shown(owner.display_name.or(owner.id)),
        count: form.items.and_then(|items| items.total),
    })
}

pub fn playlists(body: &[u8]) -> Result<Page<Playlist>, String> {
    Ok(page(read(body)?, playlist))
}

/// Reads the tracks of a playlist.
pub fn playlist_tracks(body: &[u8]) -> Result<Page<Track>, String> {
    Ok(page(read(body)?, |value| entry::<ItemForm>(value)?.item.map(Track::from)))
}

/// Reads the tracks of an album, which come without its name.
pub fn album_tracks(body: &[u8]) -> Result<Page<Track>, String> {
    Ok(page(read(body)?, |value| entry::<TrackForm>(value).map(Track::from)))
}

pub fn found(body: &[u8]) -> Result<Found, String> {
    let form: FoundForm = read(body)?;
    let tracks = form.tracks.items.into_iter().filter_map(entry::<TrackForm>).map(Track::from);
    let album = |value| {
        let form: AlbumForm = entry(value)?;
        Some((uri(form.uri)?, shown(form.name), names(form.artists)))
    };
    Ok(Found {
        tracks: tracks.filter(|track| track.uri.is_some()).collect(),
        albums: form.albums.items.into_iter().filter_map(album).collect(),
        playlists: form.playlists.items.into_iter().filter_map(playlist).collect(),
    })
}

/// The answer to a sign-in or to the renewal of a token.
#[derive(Deserialize)]
pub struct Tokens {
    pub access_token: String,
    /// The lifetime of the access token in seconds.
    pub expires_in: u64,
    pub refresh_token: Option<String>,
}

pub fn tokens(body: &[u8]) -> Result<Tokens, String> {
    let tokens: Tokens = read(body)?;
    let is_token = |text: &str| !text.is_empty() && text.bytes().all(|c| c.is_ascii_graphic());
    let is_valid =
        is_token(&tokens.access_token) && tokens.refresh_token.as_deref().is_none_or(is_token);
    if is_valid { Ok(tokens) } else { Err(DAMAGED.into()) }
}

/// The reason in an answer with an error.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reason {
    /// The word for programs, such as `NO_ACTIVE_DEVICE`.
    pub code: String,
    pub message: String,
}

/// Reads the reason from the answer of the Web API or of the server for the tokens.
pub fn reason(body: &[u8]) -> Reason {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Form {
        reason: Option<String>,
        message: Option<String>,
    }
    let value: Value = serde_json::from_slice(body).unwrap_or_default();
    match value.get("error") {
        Some(Value::String(code)) => {
            let message = value.get("error_description").and_then(Value::as_str);
            Reason { code: shown(Some(code.clone())), message: shown(message.map(str::to_owned)) }
        }
        Some(error) => {
            let form: Form = entry(error.clone()).unwrap_or_default();
            Reason { code: shown(form.reason), message: shown(form.message) }
        }
        None => Reason::default(),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const STATE: &str = r#"{
      "device": {"id": "d1", "is_active": true, "is_private_session": false, "is_restricted": false,
        "name": "Kitchen", "type": "Speaker", "volume_percent": 59, "supports_volume": true},
      "repeat_state": "context", "shuffle_state": true, "context": {"uri": "spotify:album:al"},
      "timestamp": 1, "progress_ms": 1500, "is_playing": true, "currently_playing_type": "track",
      "item": {"uri": "spotify:track:t1", "name": "One\u202e\nTwo", "duration_ms": 200000,
        "artists": [{"name": "Ann"}, {"name": null}, {"name": "Ben"}],
        "album": {"uri": "spotify:album:al", "name": "Album",
          "images": [{"url": "https://i.scdn.co/image/a", "width": 640, "height": 640}]}}}"#;

    #[test]
    fn the_state_has_the_track_and_the_device() {
        let state = playback(STATE.as_bytes()).unwrap();
        let track = state.track.unwrap();
        assert_eq!((track.title.as_str(), track.artists.as_str()), ("One Two", "Ann, Ben"));
        assert_eq!((track.album.as_str(), track.length), ("Album", 200_000));
        assert_eq!(track.covers[0].size, [640, 640]);
        assert_eq!((state.position, state.repeat, state.is_shuffled), (1500, Repeat::All, true));
        assert_eq!((state.device.name.as_str(), state.device.volume), ("Kitchen", Some(59)));
    }

    #[test]
    fn an_advertisement_is_not_a_track() {
        let body = br#"{"is_playing": true, "item": null, "currently_playing_type": "ad"}"#;
        let state = playback(body).unwrap();
        assert!(state.is_playing && state.track.is_none());
    }

    #[test]
    fn an_episode_has_its_podcast_as_the_album() {
        let body = br#"{"queue": [{"uri": "spotify:episode:e", "name": "Two", "duration_ms": 5,
          "images": [{"url": "https://i.scdn.co/image/e", "width": null, "height": null}],
          "show": {"uri": "spotify:show:s", "name": "Podcast"}}, null, 7]}"#;
        let tracks = queue(body).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!((tracks[0].album.as_str(), &tracks[0].album_uri), ("Podcast", &None));
        assert_eq!(tracks[0].covers.len(), 1);
    }

    #[test]
    fn a_missing_track_keeps_the_places_of_the_others() {
        let body = br#"{"next": "https://other.example", "items": [
          {"item": {"uri": "spotify:track:a", "name": "A"}}, {"item": null},
          {"item": {"uri": "spotify:local:x:y:z:1", "name": "File"}}]}"#;
        let page = playlist_tracks(body).unwrap();
        assert!(page.has_more);
        let names: Vec<_> =
            page.entries.iter().map(|own| own.as_ref().map(|own| own.title.as_str())).collect();
        assert_eq!(names, [Some("A"), None, Some("File")]);
        assert_eq!(page.entries[2].as_ref().unwrap().uri, None);
    }

    #[test]
    fn a_device_without_an_id_or_with_a_restriction_is_left_out() {
        let body = br#"{"devices": [{"id": "a", "name": "A"}, {"id": null, "name": "B"},
          {"id": "c", "name": "C", "is_restricted": true}]}"#;
        let devices = devices(body).unwrap();
        assert_eq!(devices.iter().map(|own| own.name.as_str()).collect::<Vec<_>>(), ["A"]);
    }

    #[test]
    fn a_reason_comes_from_both_servers() {
        let web =
            br#"{"error": {"status": 404, "message": "No device", "reason": "NO_ACTIVE_DEVICE"}}"#;
        let own = |code: &str, message: &str| Reason { code: code.into(), message: message.into() };
        assert_eq!(reason(web), own("NO_ACTIVE_DEVICE", "No device"));
        let token = br#"{"error": "invalid_grant", "error_description": "Refresh token revoked"}"#;
        assert_eq!(reason(token), own("invalid_grant", "Refresh token revoked"));
        assert_eq!(reason(b"Check settings on the dashboard"), Reason::default());
    }

    #[test]
    fn a_token_with_a_line_break_is_refused() {
        let body = |token: &str| format!(r#"{{"access_token": "{token}", "expires_in": 3600}}"#);
        assert!(tokens(body("abc").as_bytes()).is_ok());
        for token in ["", "a\\r\\nHost: b", "a b"] {
            assert!(tokens(body(token).as_bytes()).is_err(), "{token}");
        }
    }

    proptest! {
        #[test]
        fn no_answer_is_a_panic(start in 0..STATE.len(), text in "[\\[\\]{}\",:a-z0-9 ]{0,20}") {
            let start = (0..=start).rev().find(|at| STATE.is_char_boundary(*at)).unwrap_or(0);
            for body in [format!("{}{text}{}", &STATE[..start], &STATE[start..]), text.clone()] {
                let body = body.as_bytes();
                let _ = (playback(body), queue(body), devices(body), saved(body), found(body));
                let _ = (playlists(body), playlist_tracks(body), album_tracks(body), reason(body));
            }
        }
    }
}
