//! The panes that show a file. Each has its own scroll position, size and cursors.

use std::ops::Range;

use text_editor_text::{Change, Document, Place, Selection, Selections, Text};

use super::File;
use crate::last_session::StoredSight;
use crate::panes::PaneId;
use crate::screen::{Covered, View};

/// The view of a file in one pane, while another pane has the file in front.
#[derive(Clone, Debug)]
pub struct Sight {
    pane: PaneId,
    view: View,
    covered: Option<Covered>,
    width: usize,
    follows: bool,
    start: Option<Place>,
    cursors: Selections,
    /// The text to which the other fields belong.
    text: Text,
}

impl Sight {
    /// Exchanges the sight with the one in front.
    fn swap(&mut self, file: &mut File) {
        let File { document, view, covered, width, follows, start, .. } = file;
        std::mem::swap(&mut self.view, view);
        std::mem::swap(&mut self.covered, covered);
        std::mem::swap(&mut self.width, width);
        std::mem::swap(&mut self.follows, follows);
        std::mem::swap(&mut self.start, start);
        document.swap_selections(&mut self.cursors);
        self.text = document.text().clone();
    }

    /// Updates the sight after a change from `old` to `new`. The row of its cursor keeps its place. If the
    /// change inserts many lines at the cursor, which stays before them, the view stays there too.
    pub fn follow(&mut self, change: &Change, [old, new]: [&Text; 2], document: &Document) {
        let was_visible = self.view.shows(old, self.cursors.cursor());
        let mut heights = self.view.clone();
        heights.follow_change(change, old, new);
        self.view.keep_row(self.cursors.cursor(), change, [old, new], &heights);
        self.cursors = self.cursors.moved(change);
        if was_visible && !self.view.shows(new, self.cursors.cursor()) {
            self.view.reveal(new, self.cursors.cursor());
        }
        self.text = document.text().clone();
    }
}

impl File {
    /// Whether a pane shows the file.
    pub fn is_visible(&self) -> bool {
        self.pane.is_some()
    }

    pub fn is_in(&self, pane: PaneId) -> bool {
        self.panes().any(|own| own == pane)
    }

    /// Returns the panes that show the file.
    pub fn panes(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.pane.into_iter().chain(self.sights.iter().map(|sight| sight.pane))
    }

    /// Returns the pane in front.
    pub fn front(&self) -> PaneId {
        self.pane.unwrap_or_default()
    }

    /// Works on the file as a pane shows it.
    pub fn in_pane(&mut self, pane: PaneId, work: impl FnOnce(&mut Self)) {
        let front = self.front();
        self.bring(pane);
        work(self);
        self.bring(front);
    }

    /// Shows the file in a pane. If another pane shows it too, the new one starts with the same lines and
    /// cursors.
    pub fn enter(&mut self, pane: PaneId) {
        self.split(pane);
        self.bring(pane);
    }

    /// Shows the file also in another pane, which stays behind the one in front.
    pub fn split(&mut self, pane: PaneId) {
        if self.is_in(pane) {
            return;
        }
        let Self { view, covered, width, follows, start, document, .. } = &*self;
        let sight = Sight {
            pane,
            view: view.clone(),
            covered: covered.clone(),
            width: *width,
            follows: *follows,
            start: *start,
            cursors: document.selections().clone(),
            text: document.text().clone(),
        };
        if self.pane.is_some() {
            self.sights.push(sight);
        } else {
            self.pane = Some(pane);
        }
    }

    /// Moves the sight of a pane to the front, so that the view, the size and the cursors of the file are those
    /// of this pane.
    pub fn bring(&mut self, pane: PaneId) {
        let place = self.sights.iter().position(|sight| sight.pane == pane);
        let Some((place, front)) = place.zip(self.pane) else { return };
        let mut sight = self.sights.remove(place);
        let old = sight.text.clone();
        sight.swap(self);
        sight.pane = front;
        self.pane = Some(pane);
        self.sights.push(sight);
        if !self.document.text().is_same_version(&old) {
            self.renew_sight(&old);
        }
        self.show_blocks();
    }

    /// Moves the sight of a pane to the front for the keyboard focus. An undo step and the column of a
    /// vertical movement belong to one pane, so both end here.
    pub fn focus(&mut self, pane: PaneId) {
        self.bring(pane);
        let cursors = self.document.selections().clone();
        self.document.select(&cursors);
    }

    /// Returns the visible rows of each pane as one range.
    pub fn shown(&self) -> Range<usize> {
        let ranges = self.sights.iter().map(|sight| sight.view.shown());
        ranges.fold(self.view.shown(), |all, own| all.start.min(own.start)..all.end.max(own.end))
    }

    /// Closes the file in a pane. It keeps its last scroll position and cursors.
    pub fn leave(&mut self, pane: PaneId) {
        if self.pane == Some(pane) {
            if let Some(next) = self.sights.first().map(|sight| sight.pane) {
                self.focus(next);
            } else {
                self.pane = None;
            }
        }
        self.sights.retain(|sight| sight.pane != pane);
    }

    /// Returns the place in the file for the stored session. Without a pane, or if the pane is in front, this
    /// is the place in the current view.
    pub fn stored_sight(&self, pane: Option<PaneId>) -> StoredSight {
        let own = self.sights.iter().find(|sight| Some(sight.pane) == pane);
        let (view, start, cursors, text) = own.map_or_else(
            || (&self.view, self.start, self.document.selections(), self.document.text()),
            |own| (&own.view, own.start, &own.cursors, &own.text),
        );
        let cursor = text.place(cursors.cursor());
        let item = self.listing.as_ref().and_then(|listing| listing.line(cursor.line));
        StoredSight {
            cursor,
            start: start.unwrap_or_else(|| text.place(view.start(text))),
            item: item.map(|item| item.path.clone()),
        }
    }

    /// Returns to a place in the file from the last session. The next frame scrolls there. If another
    /// program has removed the end of the file since then, it shows as much of the rest as fits.
    pub fn return_to(&mut self, sight: &StoredSight) {
        let text = self.document.text();
        let is_shorter = sight.cursor.line > text.place(text.len()).line;
        let cursor = Selection::cursor(text.position(sight.cursor));
        self.document.select(&Selections::new(vec![cursor]));
        if let Some(item) = &sight.item {
            self.go_to(item);
        }
        self.start = (!is_shorter).then_some(sight.start);
        self.follows = true;
    }

    /// Fits the sight in front to the new version of the whole text, for example in a listing. The
    /// cursors stay in their lines. In a view with an input, they stay at the end, where the new lines
    /// come.
    fn renew_sight(&mut self, old: &Text) {
        let text = self.document.text().clone();
        let below = self.view.row_count(old).saturating_sub(self.view.first());
        let has_input = self.input_view().is_some();
        let mut cursors = self.document.selections().convert(|position| {
            if has_input {
                text.len().saturating_sub(old.len().saturating_sub(position))
            } else {
                text.position(old.place(position.min(old.len())))
            }
        });
        self.document.swap_selections(&mut cursors);
        self.view.renew(self.wrap(), &text);
        if has_input {
            self.view.show(self.view.row_count(&text).saturating_sub(below));
        }
    }
}

#[cfg(test)]
mod tests {
    use text_editor_protocol::FileId;
    use text_editor_text::{Edit, Selection};

    use super::*;

    /// Returns a file with 50 lines of 4 characters in a pane with 10 rows.
    fn file() -> File {
        let text = (10..60).map(|line| line.to_string()).collect::<Vec<_>>().join("!\n") + "!\n";
        let mut file = File::new(FileId(1), "/list.txt".into(), &text);
        file.enter(0);
        file.fit(10, 40, 48, false);
        file
    }

    fn put(file: &mut File, position: usize) {
        file.document.select(&Selections::new(vec![Selection::cursor(position)]));
        file.follows = true;
        file.fit(10, 40, 48, false);
    }

    fn type_at(file: &mut File, position: usize, text: &str) {
        let change = Change::new(vec![Edit::new(position..position, text)]).unwrap();
        let change = file.document.change(&change, None);
        file.follow(&change);
    }

    fn state(file: &mut File, pane: PaneId) -> (usize, usize) {
        file.bring(pane);
        (file.view.top, file.cursor())
    }

    #[test]
    fn each_pane_has_its_own_lines_and_cursors() {
        let mut file = file();
        put(&mut file, 80);
        file.split(1);
        assert_eq!(state(&mut file, 1), (11, 80));
        put(&mut file, 0);
        assert_eq!(state(&mut file, 1), (0, 0));
        assert_eq!(state(&mut file, 0), (11, 80));
        assert_eq!(file.panes().collect::<Vec<_>>(), [0, 1]);
        file.leave(0);
        assert_eq!((file.view.top, file.cursor()), (0, 0));
        assert!(file.is_visible() && !file.is_in(0));
        file.leave(1);
        assert!(!file.is_visible());
    }

    #[test]
    fn a_change_in_one_pane_does_not_move_the_text_of_the_other() {
        let mut file = file();
        put(&mut file, 80);
        file.split(1);
        file.bring(1);
        put(&mut file, 0);
        type_at(&mut file, 0, "new\nlines\n");
        assert_eq!(state(&mut file, 0), (13, 90));
        assert_eq!(file.document.text().len(), 210);
        // Undo moves the cursor of the pane in which it happens.
        file.bring(1);
        for change in file.document.undo() {
            file.follow(&change);
        }
        assert_eq!(state(&mut file, 0), (11, 80));
    }

    #[test]
    fn a_look_at_another_pane_does_not_end_an_undo_step() {
        let mut file = file();
        file.split(1);
        for letter in ["a", "b", "c"] {
            let change = file.document.insert(letter);
            file.follow(&change);
            file.bring(1);
            file.bring(0);
        }
        file.document.undo();
        assert_eq!(file.document.text().len(), 200);
    }

    #[test]
    fn a_shorter_text_keeps_the_cursors_in_their_lines() {
        let mut file = file();
        put(&mut file, 5);
        file.split(1);
        put(&mut file, 190);
        file.document.load(Text::from("a\nbc\nd"), &Change::default());
        assert_eq!(state(&mut file, 1), (0, 3));
        file.split(2);
        file.document.load(Text::from("a"), &Change::default());
        assert_eq!(state(&mut file, 0).0, 0);
        assert!(file.cursor() <= 1);
        assert_eq!(state(&mut file, 2), (0, 1));
    }
}
