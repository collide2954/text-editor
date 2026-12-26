//! Completion of the path in a prompt with the names in its folder.

use text_editor_protocol::{Answer, Call, Folder, Item, ItemKind, Problem};

use super::prompts::Prompt;
use super::{Editor, Effect, Waiting};
use crate::listing::by_name;
use crate::path;

/// The names in the folder that the input of a prompt is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Names {
    /// The folder, with a separator at the end.
    folder: String,
    /// The folders and then the files, or `None` until the host responds. The list is empty for
    /// a folder that cannot be read.
    list: Option<Vec<Name>>,
    /// Whether the response continues the completion of a `TAB` that came before it.
    completes: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Name {
    /// The name, with a separator at the end for a folder.
    text: String,
    is_folder: bool,
}

impl Names {
    const fn new(folder: String) -> Self {
        Self { folder, list: None, completes: false }
    }

    fn receive(&mut self, items: Vec<Item>) {
        let separator = path::separator(&self.folder);
        // A name with a line break, or one that is not UTF-8, cannot be typed in a prompt.
        let is_plain = |item: &Item| {
            !item.name.contains(|letter: char| letter.is_control() || letter == '\u{fffd}')
        };
        let name = |item: Item| {
            let is_folder =
                matches!(item.kind, ItemKind::Folder | ItemKind::Link { is_folder: true, .. });
            let end = if is_folder { separator } else { "" };
            Name { text: item.name + end, is_folder }
        };
        let mut list: Vec<_> = items.into_iter().filter(is_plain).map(name).collect();
        list.sort_by(|one, other| {
            other.is_folder.cmp(&one.is_folder).then_with(|| by_name(&one.text, &other.text))
        });
        self.list = Some(list);
    }

    /// Returns the names that start with a string. If there is none, the case is ignored. A name
    /// with a dot at its start needs one in the string.
    pub fn starting_with(&self, start: &str, only_folders: bool) -> Vec<&str> {
        let all = self.list.iter().flatten().filter(|name| {
            (name.is_folder || !only_folders)
                && (start.starts_with('.') || !name.text.starts_with('.'))
        });
        let all: Vec<_> = all.map(|name| name.text.as_str()).collect();
        let exact: Vec<_> = all.iter().copied().filter(|name| name.starts_with(start)).collect();
        if !exact.is_empty() {
            return exact;
        }
        let start = start.to_lowercase();
        all.into_iter().filter(|name| name.to_lowercase().starts_with(&start)).collect()
    }

    /// Delays a completion until the response. Returns whether the response is still missing.
    pub const fn delay(&mut self) -> bool {
        self.completes = self.list.is_none();
        self.completes
    }

    pub const fn cancel_delay(&mut self) {
        self.completes = false;
    }
}

/// Returns the folder that an input is in, with a separator at the end. It is unknown for `~` alone,
/// and for an empty input in `*scratch*`, which gets the current folder of the host soon.
fn folder_of(folder: Option<&str>, typed: &str) -> Option<String> {
    let full = path::from_prompt(folder, typed);
    let name = path::name(&full);
    match &full[..full.len() - name.len()] {
        "" if name.is_empty() || name == "~" => None,
        "" => Some(".".into()),
        folder => Some(folder.to_owned()),
    }
}

impl Editor {
    /// Requests the names in the folder of the input, unless the prompt already has them.
    pub(super) fn ask_for_names(&mut self) -> Vec<Effect> {
        let Some(prompt) = self.prompt.as_ref().filter(|prompt| prompt.takes_path()) else {
            return Vec::new();
        };
        let base = if prompt.is_from_home() { Some("~") } else { self.folder() };
        let folder = folder_of(base, prompt.typed());
        if prompt.names.as_ref().map(|names| &names.folder) == folder.as_ref() {
            return Vec::new();
        }
        if let Some(prompt) = &mut self.prompt {
            prompt.names = folder.clone().map(Names::new);
        }
        let Some(folder) = folder else { return Vec::new() };
        vec![self.send(Call::List { path: folder.clone() }, Waiting::Names { folder })]
    }

    pub(super) fn receive_names(
        &mut self,
        folder: &str,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let names = self.prompt.as_mut().and_then(|prompt| prompt.names.as_mut());
        let Some(names) = names.filter(|names| names.folder == folder) else { return Vec::new() };
        // A folder in the input does not have to exist, because the editor can create it.
        names.receive(match result {
            Ok(Answer::Folder(Folder { items, .. })) => items,
            _ => Vec::new(),
        });
        if !std::mem::take(&mut names.completes) {
            return Vec::new();
        }
        self.complete_prompt();
        self.ask_for_names()
    }
}

impl Prompt {
    /// Writes a folder into an empty input, and uses its names for the completion.
    pub(super) fn start_in(&mut self, folder: Folder) {
        self.input = path::join(&folder.path, "");
        let mut names = Names::new(self.input.clone());
        names.receive(folder.items);
        self.names = Some(names);
    }
}
