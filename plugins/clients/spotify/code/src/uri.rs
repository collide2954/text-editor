//! The addresses of the things on Spotify, such as `spotify:track:6rqhFgbbKwnb9MLmUQDhG6`.

use std::fmt;

/// The maximum length of an ID. Those of Spotify have 22 characters.
const LONGEST: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Track,
    Episode,
    Album,
    Playlist,
    Artist,
}

impl Kind {
    const ALL: [Self; 5] = [Self::Track, Self::Episode, Self::Album, Self::Playlist, Self::Artist];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Track => "track",
            Self::Episode => "episode",
            Self::Album => "album",
            Self::Playlist => "playlist",
            Self::Artist => "artist",
        }
    }
}

/// The address of a thing. Its ID can be a part of a path without an escape.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Uri {
    pub kind: Kind,
    id: String,
}

impl Uri {
    /// Returns `None` for an address of another kind, such as that of a file on one device.
    pub fn read(text: &str) -> Option<Self> {
        let (kind, id) = text.strip_prefix("spotify:")?.split_once(':')?;
        let kind = Kind::ALL.into_iter().find(|own| own.name() == kind)?;
        let is_id =
            (1..=LONGEST).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric());
        is_id.then(|| Self { kind, id: id.to_owned() })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the address of the page on the website, which opens the app if there is one.
    pub fn page(&self) -> String {
        format!("https://open.spotify.com/{}/{}", self.kind.name(), self.id)
    }
}

impl fmt::Display for Uri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "spotify:{}:{}", self.kind.name(), self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_names_one_thing() {
        let track = Uri::read("spotify:track:6rqhFgbbKwnb9MLmUQDhG6").unwrap();
        assert_eq!((track.kind, track.id()), (Kind::Track, "6rqhFgbbKwnb9MLmUQDhG6"));
        assert_eq!(track.to_string(), "spotify:track:6rqhFgbbKwnb9MLmUQDhG6");
        assert_eq!(track.page(), "https://open.spotify.com/track/6rqhFgbbKwnb9MLmUQDhG6");
        for kind in Kind::ALL {
            let text = format!("spotify:{}:a1", kind.name());
            assert_eq!(Uri::read(&text).unwrap().to_string(), text);
        }
    }

    #[test]
    fn an_id_cannot_change_the_path_of_a_request() {
        let long = format!("spotify:track:{}", "a".repeat(LONGEST + 1));
        for text in [
            "",
            "spotify:track:",
            "spotify:track:../me",
            "spotify:track:a?b",
            "spotify:track:a%2fb",
            "spotify:track:a:b",
            "spotify:local:Artist:Album:Title:100",
            "spotify:user:ada",
            "https://open.spotify.com/track/a",
            &long,
        ] {
            assert_eq!(Uri::read(text), None, "{text}");
        }
    }
}
