//! The prompt that finds a file of the project from some of its letters.

use std::cmp::Reverse;
use std::collections::HashMap;

use text_editor_protocol::{Answer, Call, Problem};

use super::prompts::{Prompt, Purpose};
use super::{Editor, Effect, Waiting, explain};
use crate::{fuzzy, path};

/// The number of files in the list of the prompt. The others only count.
const LISTED: usize = 500;

/// The files of a project for a prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finder {
    /// The folder that the project is around.
    folder: String,
    /// Whether the user has added the files that Git ignores.
    with_ignored: bool,
    root: String,
    paths: Vec<String>,
    /// Whether the project has more files than the list.
    is_cut: bool,
    /// The places of the files that were open before the prompt, with 0 for the last one.
    recent: HashMap<usize, usize>,
    /// The last input, and the indexes of all files that fit it.
    input: String,
    fitting: Vec<usize>,
    /// The indexes of the best ones, with the best one first.
    found: Vec<usize>,
    is_waiting: bool,
    /// The reason why there is no list.
    problem: Option<String>,
    /// The key that waits for the response.
    next: Option<Next>,
}

/// A key that needs the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// `TAB`
    Complete,
    /// `RET`
    Accept,
}

impl Finder {
    fn new(folder: String) -> Self {
        Self {
            folder,
            with_ignored: false,
            root: String::new(),
            paths: Vec::new(),
            is_cut: false,
            recent: HashMap::new(),
            input: String::new(),
            fitting: Vec::new(),
            found: Vec::new(),
            is_waiting: true,
            problem: None,
            next: None,
        }
    }

    /// Searches for the files that fit a new input.
    pub fn read(&mut self, input: &str) {
        self.next = None;
        // Each file that fits a longer input also fits the shorter one.
        if !input.starts_with(&self.input) {
            self.fitting = (0..self.paths.len()).collect();
        }
        input.clone_into(&mut self.input);
        self.find();
    }

    fn find(&mut self) {
        if self.input.trim().is_empty() {
            let mut recent: Vec<_> =
                self.recent.iter().map(|(index, place)| (place, *index)).collect();
            recent.sort_unstable();
            let others = (0..self.paths.len()).filter(|index| !self.recent.contains_key(index));
            self.found =
                recent.into_iter().map(|(_, index)| index).chain(others).take(LISTED).collect();
            return;
        }
        let fitting = fuzzy::matches(&self.input, &self.paths, &self.fitting);
        let place = |(index, points): &(usize, i32)| {
            let (path, recent) = (&self.paths[*index], self.recent.get(index).copied());
            let length = (path::name(path).len(), path.len());
            (Reverse(*points), recent.unwrap_or(usize::MAX), length, *index)
        };
        let least = least(&fitting);
        let best = fitting.iter().filter(|(_, points)| *points >= least);
        let mut found: Vec<_> = best.map(place).collect();
        self.fitting = fitting.into_iter().map(|(index, _)| index).collect();
        if found.len() > LISTED {
            found.select_nth_unstable(LISTED);
            found.truncate(LISTED);
        }
        found.sort_unstable();
        self.found = found.into_iter().map(|(.., index)| index).collect();
    }

    /// Returns the best matches with their indexes in the list of the project.
    pub fn found(&self) -> impl Iterator<Item = (usize, &str)> {
        self.found.iter().map(|index| (*index, self.paths[*index].as_str()))
    }

    /// Returns the number of all matches.
    pub fn count(&self) -> usize {
        self.fitting.len()
    }

    /// Returns the number of files in the project.
    pub const fn len(&self) -> usize {
        self.paths.len()
    }

    /// Whether the list for the input is complete.
    pub const fn is_done(&self) -> bool {
        !self.is_waiting
    }

    /// Returns the reason why a file can be missing in the list.
    pub fn about_missing(&self) -> String {
        if let Some(problem) = &self.problem {
            return problem.clone();
        }
        match (self.is_cut, self.with_ignored) {
            (true, _) => format!("The list ends after {} files", self.paths.len()),
            (_, false) => "M-i adds the ignored files".into(),
            (_, true) => String::new(),
        }
    }

    /// Returns the full path of a file.
    fn path(&self, index: usize) -> String {
        let separator = path::separator(&self.root);
        path::join(&self.root, &self.paths[index].replace('/', separator))
    }
}

impl Editor {
    /// Opens the prompt for a file of the project.
    pub(super) fn ask_for_project_file(&mut self) -> Vec<Effect> {
        let folder = self.folder().unwrap_or(".").to_owned();
        let purpose = Purpose::OpenInProject(Box::new(Finder::new(folder.clone())));
        self.ask(label(false).into(), purpose);
        self.request_files()
    }

    /// Requests the list for the prompt.
    fn request_files(&mut self) -> Vec<Effect> {
        let Some(finder) = self.finder() else { return Vec::new() };
        (finder.is_waiting, finder.problem) = (true, None);
        if self.ended.is_some() {
            // The new host then gets the request again.
            return self.start_host();
        }
        self.send_for_files().into_iter().collect()
    }

    fn send_for_files(&mut self) -> Option<Effect> {
        let finder = self.finder().filter(|finder| finder.is_waiting)?;
        let (folder, all) = (finder.folder.clone(), finder.with_ignored);
        let waiting = Waiting::ProjectFiles { folder: folder.clone(), all };
        Some(self.send(Call::ProjectFiles { folder, all }, waiting))
    }

    /// Sends the request of the open prompt to a new host.
    pub(super) fn repeat_searches(&mut self) -> Vec<Effect> {
        self.send_for_files().into_iter().chain(self.send_for_results()).collect()
    }

    /// Shows in the open prompt why it does not get a response.
    pub(super) fn stop_searches(&mut self, reason: &str) {
        self.stop_results(reason);
        if let Some(finder) = self.finder().filter(|finder| finder.is_waiting) {
            (finder.is_waiting, finder.next) = (false, None);
            finder.problem = Some(reason.to_owned());
        }
    }

    fn finder(&mut self) -> Option<&mut Finder> {
        match &mut self.prompt.as_mut()?.purpose {
            Purpose::OpenInProject(finder) => Some(finder),
            _ => None,
        }
    }

    /// Adds the ignored files to the list, or removes them. Returns `None` in any other prompt.
    pub(super) fn toggle_ignored(&mut self) -> Option<Vec<Effect>> {
        let finder = self.finder()?;
        finder.with_ignored = !finder.with_ignored;
        finder.next = None;
        let label = label(finder.with_ignored);
        if let Some(prompt) = &mut self.prompt {
            prompt.label = label.into();
        }
        Some(self.request_files())
    }

    /// Returns the place of each open file in the list, with the last visible one first. The
    /// current one is not among them.
    fn recent_in(&self, root: &str, paths: &[String]) -> HashMap<usize, usize> {
        let own = |index: usize| {
            let own = path::inside(root, self.files[index].path())?;
            let own = own.replace(path::separator(root), "/");
            paths.binary_search(&own).ok()
        };
        let found = self.others("").into_iter().filter_map(own);
        found.enumerate().map(|(place, index)| (index, place)).collect()
    }

    pub(super) fn receive_files(
        &mut self,
        folder: &str,
        all: bool,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let is_own =
            |own: &mut Finder| own.is_waiting && own.folder == folder && own.with_ignored == all;
        if self.finder().is_none_or(|own| !is_own(own)) {
            return Vec::new();
        }
        let (root, paths, is_cut) = match result {
            Ok(Answer::ProjectFiles { root, paths, is_cut }) => (root, paths, is_cut),
            Ok(_) => return Vec::new(),
            Err(problem) => {
                self.message = explain(&problem);
                return self.with_completions(|editor| {
                    editor.prompt = None;
                    Vec::new()
                });
            }
        };
        let recent = self.recent_in(&root, &paths);
        let Some(finder) = self.finder() else { return Vec::new() };
        finder.fitting = (0..paths.len()).collect();
        (finder.root, finder.paths, finder.is_cut, finder.recent) = (root, paths, is_cut, recent);
        finder.is_waiting = false;
        let next = finder.next.take();
        finder.find();
        self.choose_at(0);
        match next {
            Some(Next::Complete) => {
                self.complete_prompt();
                Vec::new()
            }
            Some(Next::Accept) => self.with_completions(Self::finish_prompt),
            None => Vec::new(),
        }
    }

    /// Whether `RET` or `TAB` has to wait for the list. It then runs with the response, unless the input
    /// changes first.
    pub(super) fn waits_for_files(&mut self, is_accepted: bool) -> bool {
        let Some(finder) = self.finder().filter(|finder| finder.is_waiting) else { return false };
        finder.next = Some(if is_accepted { Next::Accept } else { Next::Complete });
        true
    }

    /// Opens a file from the list.
    pub(super) fn open_in_project(&mut self, finder: &Finder, index: usize) -> Vec<Effect> {
        self.in_pane = false;
        self.open(&finder.path(index))
    }
}

impl Prompt {
    /// Searches for the files that fit a changed input.
    pub(super) fn find_files(&mut self) {
        if let Purpose::OpenInProject(finder) = &mut self.purpose {
            finder.read(&self.input);
        }
    }
}

/// Returns the points that a match needs for a place in the list.
fn least(fitting: &[(usize, i32)]) -> i32 {
    let mut points: Vec<_> = fitting.iter().map(|(_, points)| *points).collect();
    if points.len() <= LISTED {
        return i32::MIN;
    }
    let place = points.len() - LISTED;
    *points.select_nth_unstable(place).1
}

const fn label(with_ignored: bool) -> &'static str {
    if with_ignored { "File in project (with ignored): " } else { "File in project: " }
}
