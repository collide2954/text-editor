//! A small Spotify in memory, with one account. It checks each request like the real one.

#![allow(dead_code, reason = "each test program uses a part of it")]

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use text_editor_interface::http::Url;

pub const CLIENT: &str = "0123456789abcdef0123456789abcdef";
/// The number of tracks in the playlist `long`.
pub const LONG: usize = 120;

/// An answer that replaces the usual one.
#[derive(Clone)]
pub struct Fault {
    /// The start of the method and the path, such as `PUT /v1/me/player`.
    pub request: &'static str,
    /// The code of the answer, or 0 for a server that does not answer.
    pub code: u16,
    pub headers: &'static str,
    pub body: String,
}

impl Fault {
    /// An error of the Web API with a reason.
    pub fn new(request: &'static str, code: u16, reason: &str) -> Self {
        let error = json!({"error": {"status": code, "message": "text", "reason": reason}});
        Self { request, code, headers: "", body: error.to_string() }
    }
}

pub struct Server {
    /// The address of the server, for the pictures.
    pub address: String,
    /// The key and the token that are valid now.
    pub refresh: Option<String>,
    pub access: Option<String>,
    count: u32,
    /// The question of the last sign-in: the hash, the address and the code.
    challenge: Option<(String, String, String)>,
    pub devices: Vec<Value>,
    /// The index of the active device.
    pub active: Option<usize>,
    pub is_playing: bool,
    pub position: u64,
    pub is_shuffled: bool,
    pub repeat: String,
    pub track: usize,
    pub queue: Vec<usize>,
    pub saved: BTreeSet<String>,
    /// The number of answers that still have the state from before the last command.
    pub lag: usize,
    old: Option<(usize, Value)>,
    pub faults: Vec<Fault>,
    /// The method and the path of each request, without those for pictures.
    pub requests: Vec<String>,
    pub pictures: usize,
}

impl Server {
    fn track(&self, index: usize) -> Value {
        json!({
            "type": "track",
            "uri": format!("spotify:track:t{index}"),
            "name": format!("Track {index}"),
            "duration_ms": 200_000,
            "artists": [{"name": "Ann"}],
            "album": {
                "uri": "spotify:album:al", "name": "First Album",
                "images": [{"url": format!("{}/image/300", self.address), "width": 300, "height": 300}],
            },
        })
    }

    pub fn new() -> Self {
        let device = |id: &str, name: &str, kind: &str| {
            json!({"id": id, "name": name, "type": kind, "is_restricted": false,
                "volume_percent": 50, "supports_volume": true})
        };
        Self {
            address: "http://127.0.0.1".into(),
            refresh: None,
            access: None,
            count: 0,
            challenge: None,
            devices: vec![device("d0", "Kitchen", "Speaker"), device("d1", "Phone", "Smartphone")],
            active: Some(0),
            is_playing: true,
            position: 50_000,
            is_shuffled: false,
            repeat: "off".into(),
            track: 1,
            queue: vec![2, 3],
            saved: BTreeSet::new(),
            lag: 0,
            old: None,
            faults: Vec::new(),
            requests: Vec::new(),
            pictures: 0,
        }
    }

    /// Allows the access on the page of the sign-in, and returns the address for the browser.
    pub fn agree(&mut self, page: &str) -> String {
        let page = Url::parse(page).unwrap();
        assert_eq!(page.path(), "/authorize");
        let query: BTreeMap<_, _> = page.query_pairs().into_owned().collect();
        assert_eq!((&*query["client_id"], &*query["response_type"]), (CLIENT, "code"));
        assert_eq!(query["code_challenge_method"], "S256");
        let redirect = query["redirect_uri"].clone();
        assert!(redirect.starts_with("http://127.0.0.1:") && redirect.ends_with("/callback"));
        self.count += 1;
        let code = format!("code-{}", self.count);
        self.challenge = Some((query["code_challenge"].clone(), redirect.clone(), code.clone()));
        let mut back = Url::parse(&redirect).unwrap();
        back.query_pairs_mut().append_pair("code", &code).append_pair("state", &query["state"]);
        back.into()
    }

    /// Signs in without a browser, and returns the key.
    pub fn signed_in(&mut self) -> String {
        self.refresh = Some("refresh-0".into());
        "refresh-0".into()
    }

    pub fn state(&self) -> Value {
        let Some(active) = self.active else { return Value::Null };
        let mut device = self.devices[active].clone();
        device["is_active"] = json!(true);
        json!({
            "device": device, "is_playing": self.is_playing, "progress_ms": self.position,
            "shuffle_state": self.is_shuffled, "repeat_state": self.repeat,
            "currently_playing_type": "track", "item": self.track(self.track),
        })
    }

    /// Returns the response to a complete request, or `None` if a part of it is missing.
    pub fn respond(&mut self, request: &[u8]) -> Option<Vec<u8>> {
        let text = str::from_utf8(request).unwrap();
        let (head, body) = text.split_once("\r\n\r\n")?;
        let mut lines = head.lines();
        let mut words = lines.next().unwrap().split(' ');
        let (method, target) = (words.next().unwrap(), words.next().unwrap());
        let headers: BTreeMap<_, _> = lines
            .map(|line| line.split_once(": ").unwrap())
            .map(|(name, value)| (name.to_ascii_lowercase(), value))
            .collect();
        let length: usize = headers.get("content-length").map_or(0, |own| own.parse().unwrap());
        if body.len() < length {
            return None;
        }
        if target.starts_with("/image/") {
            assert!(!headers.contains_key("authorization"));
            self.pictures += 1;
            let picture = include_bytes!("picture.jpg");
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", picture.len());
            return Some([head.as_bytes(), picture].concat());
        }
        let line = format!("{method} {target}");
        let fault = self.faults.iter().position(|fault| line.starts_with(fault.request));
        if fault.is_some_and(|fault| self.faults[fault].code == 0) {
            return None;
        }
        self.requests.push(line.clone());
        let (code, extra, answer) = if let Some(fault) = fault {
            let Fault { code, headers, body, .. } = self.faults[fault].clone();
            (code, headers, body)
        } else {
            let token = headers.get("authorization").copied();
            let url = Url::parse(&format!("http://a{target}")).unwrap();
            let (code, answer) = self.answer(method, &url, token, body);
            (code, "", if answer.is_null() { String::new() } else { answer.to_string() })
        };
        let length = answer.len();
        Some(
            format!("HTTP/1.1 {code} Text\r\nContent-Length: {length}\r\n{extra}\r\n{answer}")
                .into(),
        )
    }

    fn answer(&mut self, method: &str, url: &Url, token: Option<&str>, body: &str) -> (u16, Value) {
        let error = |code: u16, reason: &str| {
            (code, json!({"error": {"status": code, "message": "text", "reason": reason}}))
        };
        if url.path() == "/api/token" {
            assert_eq!((method, token), ("POST", None));
            return self
                .token(&url::form_urlencoded::parse(body.as_bytes()).into_owned().collect());
        }
        let path = url.path().strip_prefix("/v1/").unwrap();
        if token != self.access.as_ref().map(|own| format!("Bearer {own}")).as_deref() {
            return (401, json!({"error": {"status": 401, "message": "Invalid access token"}}));
        }
        let query: BTreeMap<String, String> = url.query_pairs().into_owned().collect();
        let content: Value = serde_json::from_str(body).unwrap_or_default();
        match (method, path) {
            ("GET", "me/player") => match &mut self.old {
                Some((lag, old)) if *lag > 0 => {
                    *lag -= 1;
                    (200, old.clone())
                }
                _ if self.active.is_none() => (204, Value::Null),
                _ => (200, self.state()),
            },
            ("GET", "me/player/queue") => {
                let queue: Vec<_> = self.queue.iter().map(|index| self.track(*index)).collect();
                (200, json!({"currently_playing": self.track(self.track), "queue": queue}))
            }
            ("GET", "me/player/devices") => {
                let mut devices = self.devices.clone();
                for (index, device) in devices.iter_mut().enumerate() {
                    device["is_active"] = json!(self.active == Some(index));
                }
                (200, json!({"devices": devices}))
            }
            ("GET", "me/library/contains") => (200, json!([self.saved.contains(&query["uris"])])),
            ("PUT", "me/library") => {
                self.saved.insert(query["uris"].clone());
                (200, Value::Null)
            }
            ("DELETE", "me/library") => {
                self.saved.remove(&query["uris"]);
                (200, Value::Null)
            }
            ("GET", path) if path == "me/playlists" || !path.starts_with("me/") => {
                self.list(path, &query)
            }
            (_, path) if path.starts_with("me/player") => {
                if self.lag > 0 {
                    self.old = Some((self.lag, self.state()));
                }
                let device = query
                    .get("device_id")
                    .cloned()
                    .or_else(|| content["device_ids"][0].as_str().map(str::to_owned));
                if let Some(device) = device {
                    self.active = self.devices.iter().position(|own| own["id"] == *device);
                }
                if self.active.is_none() {
                    return error(404, "NO_ACTIVE_DEVICE");
                }
                self.command(method, path, &query, &content);
                (204, Value::Null)
            }
            _ => panic!("{method} {path}"),
        }
    }

    /// Returns a part of a list, or the results of a search.
    fn list(&self, path: &str, query: &BTreeMap<String, String>) -> (u16, Value) {
        let number = |name: &str| query.get(name).map_or(0, |own| own.parse().unwrap());
        match path {
            "me/playlists" => {
                assert_eq!(query["limit"], "50");
                let list = |id: &str, name: &str, count: usize| {
                    json!({"uri": format!("spotify:playlist:{id}"), "name": name,
                        "owner": {"id": "ada", "display_name": "Ada"}, "items": {"total": count}})
                };
                let own = [list("long", "Long", LONG), Value::Null, list("theirs", "Theirs", 30)];
                let items = if number("offset") == 0 { &own[..] } else { &[] };
                (200, json!({"items": items, "next": null}))
            }
            "playlists/theirs/items" => (404, json!({"error": {"status": 404, "message": "text"}})),
            "playlists/long/items" => {
                let (start, limit) = (number("offset"), number("limit"));
                let end = (start + limit).min(LONG);
                let items: Vec<_> =
                    (start..end).map(|index| json!({"item": self.track(index)})).collect();
                let next = (end < LONG).then_some("https://elsewhere.example/next");
                (200, json!({"items": items, "next": next}))
            }
            "albums/al/tracks" => {
                let items: Vec<_> = (0..4)
                    .map(|index| {
                        let mut track = self.track(index);
                        track.as_object_mut().unwrap().remove("album");
                        track
                    })
                    .collect();
                (200, json!({"items": items, "next": null}))
            }
            "search" => {
                assert!(number("limit") <= 10);
                let text = query["q"].as_str();
                let mut found = self.track(9);
                found["name"] = json!(format!("{text} song"));
                let album = json!({"uri": "spotify:album:al", "name": "First Album",
                    "artists": [{"name": "Ann"}]});
                let none = json!([]);
                let is_none = text == "nothing";
                (
                    200,
                    json!({
                        "tracks": {"items": if is_none { none.clone() } else { json!([found]) }},
                        "albums": {"items": if is_none { none.clone() } else { json!([album, null]) }},
                        "playlists": {"items": none},
                    }),
                )
            }
            _ => panic!("{path}"),
        }
    }

    fn command(
        &mut self,
        method: &str,
        path: &str,
        query: &BTreeMap<String, String>,
        content: &Value,
    ) {
        let index = |uri: &str| uri.strip_prefix("spotify:track:t").unwrap().parse().unwrap();
        match (method, path) {
            ("PUT", "me/player") => {}
            ("PUT", "me/player/play") => {
                self.is_playing = true;
                if let Some(uri) = content["uris"][0].as_str() {
                    self.track = index(uri);
                } else if content["context_uri"].is_string() {
                    let place = content["offset"]["position"].as_u64().unwrap_or(0);
                    self.track = usize::try_from(place).unwrap();
                }
            }
            ("PUT", "me/player/pause") => self.is_playing = false,
            ("POST", "me/player/next") => self.track += 1,
            ("POST", "me/player/previous") => self.track -= 1,
            ("PUT", "me/player/seek") => self.position = query["position_ms"].parse().unwrap(),
            ("PUT", "me/player/volume") => {
                let volume: u64 = query["volume_percent"].parse().unwrap();
                self.devices[self.active.unwrap()]["volume_percent"] = json!(volume);
            }
            ("PUT", "me/player/shuffle") => self.is_shuffled = query["state"] == "true",
            ("PUT", "me/player/repeat") => self.repeat.clone_from(&query["state"]),
            ("POST", "me/player/queue") => self.queue.push(index(&query["uri"])),
            _ => panic!("{method} {path}"),
        }
    }

    fn token(&mut self, form: &BTreeMap<String, String>) -> (u16, Value) {
        assert_eq!(form["client_id"], CLIENT);
        let is_valid = match form["grant_type"].as_str() {
            "authorization_code" => {
                let (challenge, redirect, code) = self.challenge.take().unwrap();
                let hash = URL_SAFE_NO_PAD.encode(Sha256::digest(&form["code_verifier"]));
                (hash, &form["redirect_uri"], &form["code"]) == (challenge, &redirect, &code)
            }
            "refresh_token" => self.refresh.as_ref() == Some(&form["refresh_token"]),
            _ => false,
        };
        if !is_valid {
            return (400, json!({"error": "invalid_grant", "error_description": "revoked"}));
        }
        self.count += 1;
        let (access, refresh) =
            (format!("access-{}", self.count), format!("refresh-{}", self.count));
        self.access = Some(access.clone());
        self.refresh = Some(refresh.clone());
        (
            200,
            json!({"access_token": access, "token_type": "Bearer", "scope": "",
            "expires_in": 3600, "refresh_token": refresh}),
        )
    }
}
