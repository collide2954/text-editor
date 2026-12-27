//! The search in the prompt.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use text_editor_interface::text::cut;
use text_editor_interface::{Answer, Choice, Form};
use tokio::time::sleep;

use super::Desk;
use super::commands::{title, unique};
use crate::api::Action;
use crate::model::{Found, Track};
use crate::uri::Uri;
use crate::view::List;

/// The time without a new letter before a search starts, so that a word is one request.
const PAUSE: Duration = Duration::from_millis(400);
/// The maximum width of a title in cells, so that the artists have a place beside it.
const WIDEST: usize = 48;

/// A result of the search.
#[derive(Clone, Debug)]
enum Result {
    Track(Track),
    List(List),
}

/// The results of one prompt. A name always means the same thing, because the user can choose from the
/// results for an earlier text.
#[derive(Debug, Default)]
struct Results {
    /// The rows of all results until now, with their things.
    known: Vec<(Choice, Uri, Result)>,
    /// The rows for each input.
    texts: HashMap<String, Vec<Choice>>,
}

impl Results {
    fn add(&mut self, text: &str, found: Found) -> Vec<Choice> {
        let mut rows = Vec::new();
        for track in found.tracks {
            let Some(uri) = track.uri.clone() else { continue };
            let (name, detail) = (track.title.clone(), track.artists.clone());
            rows.push(self.row(&name, &detail, "track", uri, Result::Track(track)));
        }
        for (uri, name, artists) in found.albums {
            let list = List::new(uri.clone(), name.clone(), artists.clone());
            rows.push(self.row(&name, &artists, "album", uri, Result::List(list)));
        }
        for own in found.playlists {
            let list = List::new(own.uri.clone(), own.name.clone(), own.owner.clone());
            rows.push(self.row(&own.name, &own.owner, "playlist", own.uri, Result::List(list)));
        }
        self.texts.insert(text.to_owned(), rows.clone());
        rows
    }

    fn row(&mut self, name: &str, detail: &str, help: &str, uri: Uri, result: Result) -> Choice {
        if let Some((choice, ..)) = self.known.iter().find(|(_, own, _)| *own == uri) {
            return choice.clone();
        }
        let taken: Vec<_> = self.known.iter().map(|(choice, ..)| choice.clone()).collect();
        let name = unique(&cut(name, WIDEST), &taken);
        let choice = Choice { name, detail: cut(detail, WIDEST), help: help.to_owned() };
        self.known.push((choice.clone(), uri, result));
        choice
    }
}

impl Desk {
    /// Finds a track, an album or a playlist while the user types.
    pub(super) async fn search(&self) -> std::result::Result<(), String> {
        let results = RefCell::new(Results::default());
        let find = async |text: String| self.find(text.trim(), &results).await;
        let Some(name) = self.questions.search("Search Spotify: ".into(), find).await else {
            return Ok(());
        };
        let known = results.into_inner().known;
        let result = known.into_iter().find(|(choice, ..)| choice.name == name);
        match result {
            Some((_, _, Result::Track(track))) => self.use_track(track).await,
            Some((_, _, Result::List(list))) => {
                self.open_list(list);
                Ok(())
            }
            None => Err(format!("Spotify did not find {name}")),
        }
    }

    async fn find(
        &self,
        text: &str,
        results: &RefCell<Results>,
    ) -> std::result::Result<Vec<Choice>, String> {
        if text.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(rows) = results.borrow().texts.get(text) {
            return Ok(rows.clone());
        }
        sleep(PAUSE).await;
        let found = self.api.search(text).await.map_err(|failure| failure.to_string())?;
        let rows = results.borrow_mut().add(text, found);
        if rows.is_empty() { Err("Nothing was found".into()) } else { Ok(rows) }
    }

    async fn use_track(&self, track: Track) -> std::result::Result<(), String> {
        let actions = ["play", "add to the queue", "open the album", "save"];
        let choice = |name: &str| Choice { name: name.to_owned(), ..Choice::default() };
        let form = Form::Choice { choices: actions.map(choice).to_vec() };
        let label = format!("{} on Spotify: ", title(&track));
        let Some(Answer::Text(name)) = self.questions.ask(label, form).await else { return Ok(()) };
        let uri = || track.uri.clone().ok_or_else(|| "This track cannot be used".to_owned());
        match name.as_str() {
            "play" => self.order(Action::PlayTrack(uri()?), true),
            "add to the queue" => self.order(Action::Add(uri()?, title(&track)), false),
            "open the album" => return self.open_album(&track),
            "save" => return self.save_track(track).await,
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_name_means_one_thing_in_all_results() {
        let track = |id: &str| Track {
            uri: Uri::read(&format!("spotify:track:{id}")),
            title: "Same".into(),
            ..Track::default()
        };
        let found = |ids: &[&str]| Found {
            tracks: ids.iter().map(|id| track(id)).collect(),
            ..Found::default()
        };
        let mut results = Results::default();
        let names = |rows: Vec<Choice>| rows.into_iter().map(|row| row.name).collect::<Vec<_>>();
        assert_eq!(names(results.add("s", found(&["a", "b"]))), ["Same", "Same 2"]);
        assert_eq!(names(results.add("sa", found(&["c", "b", "a"]))), ["Same 3", "Same 2", "Same"]);
        assert_eq!(names(results.texts["s"].clone()), ["Same", "Same 2"]);
    }
}
