//! The view with the tracks of a playlist or an album.

use text_editor_interface::text::{cut, length};
use text_editor_interface::{Line, Piece, Tone, View};

use super::{Columns, GAP, INDENT, Item, LIST, LIST_KEYS, head, problem, text};
use crate::logo;
use crate::model::Track;
use crate::player::clock;
use crate::uri::{Kind, Uri};

/// The smallest width of the number of a track.
const DIGITS: usize = 3;

/// A playlist or an album with the tracks that are loaded.
#[derive(Clone, Debug)]
pub struct List {
    pub uri: Uri,
    pub name: String,
    /// The owner or the artists.
    pub owner: String,
    /// The tracks, with `None` for one that is not available.
    pub tracks: Vec<Option<Track>>,
    pub has_more: bool,
    pub problem: Option<String>,
    /// The track that gets the cursor as soon as it is loaded.
    pub goal: Option<Uri>,
}

impl List {
    pub const fn new(uri: Uri, name: String, owner: String) -> Self {
        let tracks = Vec::new();
        Self { uri, name, owner, tracks, has_more: true, problem: None, goal: None }
    }

    pub fn track(&self, index: usize) -> Option<&Track> {
        self.tracks.get(index)?.as_ref()
    }
}

/// Returns the view of a list. `present` is the track that plays.
pub fn show(list: &List, present: Option<&Uri>, width: usize) -> View {
    let mut lines = head(&LIST_KEYS, width);
    lines.extend(logo::lines(INDENT));
    let name = cut(&list.name, width.saturating_sub(INDENT) / 2);
    let owner = INDENT + length(&name) + GAP;
    let mut pieces = vec![
        Piece::new(INDENT, name, Tone::Head),
        Piece::new(owner, cut(&list.owner, width.saturating_sub(owner)), Tone::Quiet),
    ];
    pieces.retain(|piece| !piece.text.is_empty());
    lines.push(Line { pieces, item: Some(Item::All.number()), strip: None });
    // The columns stay in their place while the rest of a long list loads.
    let digits = list.tracks.len().to_string().len().max(DIGITS);
    let first = INDENT + digits + GAP;
    // The tracks of an album come without its name.
    let parts: &[usize] = if list.uri.kind == Kind::Album { &[3, 2] } else { &[4, 3, 3] };
    let columns = Columns::new(first, parts, width);
    let line = |(index, track): (usize, &Option<Track>)| {
        let number = format!("{:>digits$}", index + 1);
        let mut pieces = Vec::new();
        if let Some(track) = track {
            let is_present = track.uri.is_some() && track.uri.as_ref() == present;
            if is_present {
                pieces.push(Piece::new(0, ">", Tone::Head));
            }
            let tone = if is_present { Tone::Head } else { Tone::Plain };
            pieces.push(Piece::new(INDENT, number, Tone::Quiet));
            let texts =
                [(&*track.title, tone), (&track.artists, Tone::Quiet), (&track.album, Tone::Quiet)];
            pieces.extend(columns.row(&texts[..parts.len()], &clock(track.length)));
        } else {
            pieces.push(Piece::new(INDENT, number, Tone::Quiet));
            pieces.push(Piece::new(first, "Not available", Tone::Quiet));
        }
        Line { pieces, item: Some(Item::Track(index).number()), strip: None }
    };
    lines.extend(list.tracks.iter().enumerate().map(line));
    if let Some(reason) = &list.problem {
        lines.push(problem(reason, width));
    } else if list.has_more {
        lines.extend(columns.bars());
    } else if list.tracks.is_empty() {
        lines.push(text(INDENT, "This list is empty", Tone::Quiet));
    }
    View {
        id: LIST,
        name: "*spotify-list*".into(),
        kind: "spotify-list".into(),
        status: list.name.clone(),
        is_unfinished: false,
        lines,
        input: None,
    }
}

#[cfg(test)]
mod tests {
    use text_editor_interface::skeleton;

    use super::*;
    use crate::view::tests::below_logo;

    fn track(id: &str, title: &str) -> Track {
        Track {
            uri: Uri::read(&format!("spotify:track:{id}")),
            title: title.into(),
            artists: "Ann".into(),
            album: "First".into(),
            length: 61_000,
            ..Track::default()
        }
    }

    #[test]
    fn a_list_marks_the_track_that_plays() {
        let mut list =
            List::new(Uri::read("spotify:playlist:p").unwrap(), "Mix".into(), "ada".into());
        let waiting = show(&list, None, 60);
        assert_eq!(waiting.lines.iter().filter(|line| skeleton::is_pending(line)).count(), 12);
        list.tracks = vec![Some(track("a", "One")), None, Some(track("b", "Two"))];
        list.has_more = false;
        let present = Uri::read("spotify:track:b");
        assert_eq!(
            below_logo(&show(&list, present.as_ref(), 60)),
            [
                "  Mix  ada",
                "    1  One             Ann         First              1:01",
                "    2  Not available",
                ">   3  Two             Ann         First              1:01",
            ]
        );
        list.uri = Uri::read("spotify:album:p").unwrap();
        let line = below_logo(&show(&list, None, 60))[1].clone();
        assert!(!line.contains("First"), "{line}");
    }

    #[test]
    fn a_list_that_is_not_shared_can_still_play() {
        let mut list =
            List::new(Uri::read("spotify:playlist:p").unwrap(), "Mix".into(), String::new());
        (list.has_more, list.problem) = (false, Some("Not shared".into()));
        let view = show(&list, None, 60);
        assert_eq!(below_logo(&view), ["  Mix", "  Not shared"]);
        assert!(view.lines.iter().any(|line| line.item == Some(Item::All.number())));
    }
}
