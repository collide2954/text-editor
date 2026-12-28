//! The prompt that searches the project while the user types, with the results in a pane.

use text_editor_protocol::{Answer, Call, Problem};
use text_editor_text::{Query, Selection, Selections};

use super::found::EarlierResults;
use super::prompts::{Prompt, Purpose};
use super::search::{LastSearch, NO_SEARCH};
use super::{CANCEL, Editor, Effect, Waiting, explain};
use crate::command::Command;
use crate::file::File;
use crate::key::{Key, Name};
use crate::panes::{Direction, PaneId, Slot};
use crate::results::{Results, Search};
use crate::screen::Hint;
use crate::terminal::height;

/// The input of a search in the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    search: Search,
    /// The reason why the input cannot be searched.
    problem: Option<String>,
    is_waiting: bool,
    /// Whether `RET` waits for the results.
    is_accepted: bool,
    /// The index of the match at the cursor.
    current: Option<usize>,
    /// Whether the results on the screen belong to this prompt.
    has_results: bool,
}

/// The window before a search in the project, for a search that is canceled.
#[derive(Debug, Default)]
pub struct Before {
    pane: PaneId,
    in_tool: bool,
    /// The pane that the search has opened.
    opened: Option<PaneId>,
    /// Whether the results are in the pane of another buffer.
    covers: bool,
    earlier: Option<EarlierResults>,
}

impl Probe {
    fn label(&self) -> &'static str {
        match (self.search.is_regex, self.search.all) {
            (false, false) => "Search in project: ",
            (true, false) => "Regex search in project: ",
            (false, true) => "Search in project (with ignored): ",
            (true, true) => "Regex search in project (with ignored): ",
        }
    }
}

impl Editor {
    pub(super) fn ask_for_project_search(&mut self) {
        if self.is_bringing() {
            return;
        }
        let folder = self.folder().unwrap_or(".").to_owned();
        self.before =
            Before { pane: self.panes.current, in_tool: self.in_pane, ..Before::default() };
        let probe = Probe {
            search: Search { folder, ..Search::default() },
            problem: None,
            is_waiting: false,
            is_accepted: false,
            current: None,
            has_results: false,
        };
        self.ask(probe.label().into(), Purpose::SearchProject(Box::new(probe)));
    }

    /// Whether files still open for changes in the results. Other results would lose these changes.
    fn is_bringing(&mut self) -> bool {
        let is_waiting = self.results().is_some_and(|results| results.waiting().next().is_some());
        if is_waiting {
            self.message = "The files with the last changes are still opening".into();
        }
        is_waiting
    }

    pub(super) const fn is_searching_project(&self) -> bool {
        matches!(self.prompt, Some(Prompt { purpose: Purpose::SearchProject(_), .. }))
    }

    const fn probe(&mut self) -> Option<(&mut Probe, &mut String)> {
        match &mut self.prompt {
            Some(Prompt { purpose: Purpose::SearchProject(probe), input, .. }) => {
                Some((probe, input))
            }
            _ => None,
        }
    }

    pub(super) fn press_in_project_search(&mut self, key: Key) -> Vec<Effect> {
        let command = self.keys.get([key].as_slice()).copied();
        let has_alt = |letter| key.name == Name::Character(letter) && key.alt && !key.control;
        match command {
            _ if key == CANCEL || key.name == Name::Escape => {
                self.cancel_project_search();
                Vec::new()
            }
            _ if key.name == Name::Enter => self.finish_project_search(),
            _ if has_alt('r') => self.change_probe(|search| search.is_regex = !search.is_regex),
            _ if has_alt('i') => self.change_probe(|search| search.all = !search.all),
            Some(Command::Search) => self.step_project_search(true),
            Some(Command::SearchBackward) => self.step_project_search(false),
            _ if key.name == Name::Tab && !key.shift => {
                self.paste_in_prompt("\t");
                self.search_project()
            }
            _ => {
                let mut effects = self.press_in_line(key);
                effects.extend(self.search_project());
                effects
            }
        }
    }

    fn change_probe(&mut self, change: impl FnOnce(&mut Search)) -> Vec<Effect> {
        if let Some(prompt) = &mut self.prompt
            && let Purpose::SearchProject(probe) = &mut prompt.purpose
        {
            change(&mut probe.search);
            prompt.label = probe.label().into();
        }
        self.request_results()
    }

    /// Searches again if the input has changed.
    pub(super) fn search_project(&mut self) -> Vec<Effect> {
        let Some((probe, input)) = self.probe() else { return Vec::new() };
        if probe.search.input == *input {
            return Vec::new();
        }
        self.request_results()
    }

    fn request_results(&mut self) -> Vec<Effect> {
        let Some((probe, input)) = self.probe() else { return Vec::new() };
        input.clone_into(&mut probe.search.input);
        (probe.problem, probe.is_accepted, probe.is_waiting) = (None, false, false);
        if input.is_empty() {
            let search = probe.search.clone();
            if probe.has_results {
                self.show_results(Results::new(search, "", Vec::new(), false));
            }
            return Vec::new();
        }
        if let Err(problem) = Query::new(input, probe.search.is_regex) {
            probe.problem = Some(problem);
            return Vec::new();
        }
        probe.is_waiting = true;
        let search = probe.search.clone();
        vec![self.request_search(search)]
    }

    fn request_search(&mut self, search: Search) -> Effect {
        let Search { folder, input, is_regex, all } = search.clone();
        self.send(Call::Search { folder, input, is_regex, all }, Waiting::Results { search })
    }

    /// Searches again for the results on the screen.
    pub(super) fn renew_results(&mut self) -> Vec<Effect> {
        let search = self.results().map(|results| results.search.clone());
        match search.filter(|search| !search.input.is_empty()) {
            Some(search) if !self.is_bringing() => vec![self.request_search(search)],
            _ => Vec::new(),
        }
    }

    pub(super) fn receive_results(
        &mut self,
        search: Search,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let probe = self.probe().map(|(probe, _)| probe);
        let is_prompt = probe.is_some();
        let is_own = probe.is_none_or(|probe| probe.is_waiting && probe.search == search);
        let is_again = || self.results().is_some_and(|results| results.search == search);
        if !is_own || !is_prompt && !is_again() {
            return Vec::new();
        }
        let results = match result {
            Ok(Answer::Found { root, files, is_cut }) => Results::new(search, &root, files, is_cut),
            // A newer search has stopped this one.
            Ok(_) | Err(Problem::Stopped) => return Vec::new(),
            Err(problem) => {
                if is_prompt {
                    self.cancel_project_search();
                }
                self.message = explain(&problem);
                return Vec::new();
            }
        };
        if !is_prompt {
            self.renew_shown(results);
            return Vec::new();
        }
        let count = results.matches().len();
        // Without a match, only a pane that is already open changes.
        let is_there = self.results_index().is_some_and(|index| self.files[index].is_visible());
        let is_shown = count > 0 || is_there;
        if is_shown {
            self.show_results(results);
        }
        let Some((probe, _)) = self.probe() else { return Vec::new() };
        probe.is_waiting = false;
        probe.has_results |= is_shown;
        probe.current = (count > 0).then_some(0);
        let is_accepted = std::mem::take(&mut probe.is_accepted);
        self.reach_result();
        if is_accepted { self.finish_project_search() } else { Vec::new() }
    }

    /// Replaces the results with those of the same search. The cursor stays in its line.
    fn renew_shown(&mut self, results: Results) {
        if self.is_bringing() {
            return;
        }
        let Some(index) = self.results_index() else { return };
        let file = &mut self.files[index];
        let (place, view) = (file.document.text().place(file.cursor()), file.view.clone());
        let count = results.matches().len();
        file.show_results(results);
        let head = file.document.text().position(place);
        file.document.select(&Selections::new(vec![Selection::cursor(head)]));
        file.view.restore(&view, file.document.text());
        self.bind_all();
        self.message = match count {
            0 => "No match".into(),
            1 => "One match".into(),
            _ => format!("{count} matches"),
        };
    }

    /// Shows results in the pane that already has some, or else in a new one below the current pane.
    fn show_results(&mut self, results: Results) {
        self.in_pane = false;
        self.settle_panes();
        if let Some(index) = self.results_index() {
            let earlier = self.files[index].show_results(results);
            let is_first = self.probe().is_some_and(|(probe, _)| !probe.has_results);
            if is_first {
                self.before.earlier = earlier;
            }
        } else {
            self.files.push(File::of_results(results));
        }
        self.bind_all();
        let Some(index) = self.results_index() else { return };
        if self.files[index].is_in(self.panes.current) {
            return;
        }
        let shown = self.files[index].panes().next();
        if let Some(pane) = shown {
            self.focus_pane(pane);
            return;
        }
        let slot = Slot::File(self.panes.current);
        let extent = self.file_extent();
        if self.panes.has_room(extent, Direction::Below) {
            let pane = self.panes.split_off(slot, height(self.size.0), extent.rows);
            self.file_mut().split(pane);
            self.focus_pane(pane);
            self.before.opened = Some(pane);
        } else {
            self.before.covers = true;
        }
        self.show(index);
    }

    fn step_project_search(&mut self, is_forward: bool) -> Vec<Effect> {
        let last = self.last_search.clone();
        let count = self.results().map_or(0, |results| results.matches().len());
        let Some((probe, input)) = self.probe() else { return Vec::new() };
        if input.is_empty() {
            let Some(last) = last else {
                probe.problem = Some(NO_SEARCH.into());
                return Vec::new();
            };
            *input = last.input;
            return self.change_probe(|search| search.is_regex = last.is_regex);
        }
        let step = if is_forward { 1 } else { count.saturating_sub(1) };
        if let Some(current) = probe.current {
            probe.current = (current + step).checked_rem(count);
            self.reach_result();
        }
        Vec::new()
    }

    /// Moves the cursor to the current match.
    fn reach_result(&mut self) {
        let current = self.probe().and_then(|(probe, _)| probe.current);
        let Some(results) = self.results_mut() else { return };
        results.current = current;
        let found = current.and_then(|current| results.matches().get(current)).cloned();
        if let Some(found) = found.filter(|_| self.in_results()) {
            self.reach(None, Some(Selection { anchor: found.end, head: found.start }));
        }
    }

    /// Closes the prompt with the cursor at the current match.
    fn finish_project_search(&mut self) -> Vec<Effect> {
        let Some((probe, input)) = self.probe() else { return Vec::new() };
        if input.is_empty() {
            return self.step_project_search(true);
        }
        if probe.problem.is_some() {
            return Vec::new();
        }
        if probe.is_waiting {
            probe.is_accepted = true;
            return Vec::new();
        }
        if probe.current.is_none() {
            let message = format!("No match for {input}");
            self.cancel_project_search();
            self.message = message;
            return Vec::new();
        }
        self.close_project_search();
        Vec::new()
    }

    /// Closes the prompt, and keeps its input for the next search.
    fn close_project_search(&mut self) {
        if let Some((probe, input)) = self.probe()
            && !input.is_empty()
        {
            let (input, is_regex) = (input.clone(), probe.search.is_regex);
            self.last_search = Some(LastSearch { input, is_regex, is_forward: true });
        }
        self.prompt = None;
        self.before = Before::default();
        if let Some(results) = self.results_mut() {
            results.current = None;
        }
    }

    /// Closes the prompt, and shows the window as it was before.
    pub(super) fn cancel_project_search(&mut self) {
        let has_results = self.probe().is_some_and(|(probe, _)| probe.has_results);
        let before = std::mem::take(&mut self.before);
        self.close_project_search();
        let Some(index) = self.results_index().filter(|_| has_results) else { return };
        let Before { pane, in_tool, opened, covers, earlier } = before;
        if let Some(opened) = opened {
            self.focus_pane(pane);
            self.panes.close(Slot::File(opened));
            self.files[index].leave(opened);
        }
        let is_new = earlier.is_none();
        if let Some(earlier) = earlier {
            self.files[index].restore_results(earlier);
            self.bind_all();
        }
        if covers && !is_new {
            // The buffer from before was the last one in this pane.
            let others = (0..self.files.len()).filter(|other| *other != index);
            if let Some(last) = others.max_by_key(|other| self.files[*other].shown) {
                self.show(last);
            }
        } else if is_new {
            self.remove(index);
        }
        self.focus_pane(pane);
        self.in_pane = in_tool && self.has_pane();
    }

    /// Returns the number of matches or the problem of the input, for the right end of the minibuffer.
    pub(super) fn note_of_project_search(&self) -> Option<String> {
        let Some(Prompt { purpose: Purpose::SearchProject(probe), .. }) = &self.prompt else {
            return None;
        };
        if let Some(problem) = &probe.problem {
            return Some(problem.clone());
        }
        if probe.search.input.is_empty() {
            return Some(String::new());
        }
        if !probe.has_results {
            return Some(if probe.is_waiting { "Searching" } else { "No match" }.into());
        }
        let results = self.results()?;
        let (count, files) = (results.matches().len(), results.files());
        let Some(current) = probe.current.filter(|_| count > 0) else {
            return Some("No match".into());
        };
        let more = if results.is_cut { "+" } else { "" };
        let noun = if files == 1 { "file" } else { "files" };
        Some(format!("{} of {count}{more} in {files}{more} {noun}", current + 1))
    }

    pub(super) fn hint_of_project_search(&self) -> Option<Hint> {
        let Some(Prompt { purpose: Purpose::SearchProject(probe), .. }) = &self.prompt else {
            return None;
        };
        let is_empty = !probe.is_waiting && probe.current.is_none() && probe.problem.is_none();
        let is_empty = is_empty && !probe.search.input.is_empty() && !probe.search.all;
        is_empty.then(|| Hint {
            about: "M-i adds the ignored files".into(),
            has_pane: true,
            ..Hint::default()
        })
    }
}
