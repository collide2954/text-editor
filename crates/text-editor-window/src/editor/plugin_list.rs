//! The `*plugins*` buffer, which lists the plugins with their versions, like `list-packages` in Emacs.

use std::collections::{BTreeMap, BTreeSet};

use text_editor_interface::text::{cut, length, wrap};
use text_editor_interface::{Line, Piece, Tone, View, ViewId, keys};
use text_editor_plugin::{CodeCommand, CodeFile, Manifest, ServerProgram, Version};
use text_editor_protocol::PluginVersion;

use super::prompts::{Prompt, Purpose};
use super::{Editor, Effect};
use crate::catalog;
use crate::command::Command;
use crate::file::File;
use crate::path;
use crate::plugin_view::PluginView;
use crate::plugins::{Download, PluginJob};
use crate::releases::Newest;

/// The plugin of this view. No plugin has this ID, because an ID starts with a letter.
const EDITOR: &str = "";
const LIST: ViewId = ViewId(0);
const INDENT: usize = 2;
const GAP: usize = 3;
/// The cells of the label before a detail.
const LABEL: usize = 10;
/// The first cell of a detail.
const DETAIL: usize = 2 * INDENT + LABEL;
/// The smallest width for the help beside a command.
const HELP: usize = 24;
/// The smallest width for the versions on GitHub after the other columns.
const NOTE: usize = 18;
/// The keys above the list with their actions.
const KEYS: [(&str, &str); 8] = [
    ("i", "install"),
    ("d", "remove"),
    ("r", "restore the previous version"),
    ("RET", "show or hide details"),
    ("l", "load from a file"),
    ("U", "update all plugins"),
    ("g", "show versions on GitHub"),
    ("q", "close this list"),
];

#[derive(Debug, Default)]
pub(super) struct PluginList {
    /// The IDs of all plugins that were ever in the list. The index of an ID is the item of its line.
    ids: Vec<String>,
    /// The IDs of the plugins with visible details.
    open: BTreeSet<String>,
    /// The releases on GitHub, after a check.
    newest: BTreeMap<String, Result<Newest, String>>,
    /// The manifests of the active plugins, as far as they are known.
    manifests: Vec<Manifest>,
    /// The folder of the file that was shown before the list.
    folder: Option<String>,
    /// The width of the pane for which the lines are laid out.
    width: usize,
}

impl PluginList {
    pub(super) fn manifest(&self, id: &str) -> Option<&Manifest> {
        self.manifests.iter().find(|own| own.id == id)
    }
}

/// A plugin in the list.
struct Entry<'a> {
    id: &'a str,
    name: &'a str,
    kind: &'a str,
    active: Option<&'a PluginVersion>,
    manifest: Option<&'a Manifest>,
    newest: Option<&'a Result<Newest, String>>,
    is_downloading: bool,
}

impl Entry<'_> {
    fn version(&self) -> &str {
        self.active.map_or("", |own| &own.version)
    }

    /// Returns the newest version on GitHub if it is newer than the active one.
    fn newer(&self) -> Option<&Version> {
        let release = self.newest?.as_ref().ok()?.release.as_ref()?;
        let own: Option<Version> = self.version().parse().ok();
        Some(&release.version).filter(|version| own.as_ref().is_none_or(|own| own < *version))
    }

    /// Whether GitHub has a newer version of the active plugin.
    fn is_outdated(&self) -> bool {
        self.active.is_some_and(|own| own.file.is_none())
            && !self.is_downloading
            && self.newer().is_some()
    }

    /// Returns the installed version. One that is not from GitHub also has the name of its file.
    fn installed(&self) -> String {
        let file = self.active.and_then(|own| own.file.as_ref());
        let file = file.map_or_default(|file| format!(" from {}", path::name(file)));
        format!("{}{file}", self.version())
    }

    /// Returns the text of the last column with its tone. This is the newest version on GitHub, or the
    /// reason why there is none.
    fn note(&self) -> Option<(String, Tone)> {
        if self.is_downloading {
            return Some(("downloading".into(), Tone::Quiet));
        }
        if let Some(version) = self.newer() {
            let tone = if self.is_outdated() { Tone::New } else { Tone::Quiet };
            return Some((version.to_string(), tone));
        }
        let text = match self.newest? {
            Err(error) => error.clone(),
            Ok(Newest { misfit: Some(misfit), .. }) => misfit.clone(),
            Ok(Newest { release: Some(release), .. }) => release.version.to_string(),
            Ok(_) => "no release yet".into(),
        };
        Some((text, Tone::Quiet))
    }

    /// Returns the details below the plugin except its commands, each with a label or an empty string.
    fn details(&self) -> Vec<(&str, String)> {
        let file = self.active.and_then(|own| own.file.clone());
        let mut details: Vec<_> = file.map(|file| ("From", file)).into_iter().collect();
        let known = catalog::find(self.id).map_or(&[][..], |known| known.extensions);
        let (extensions, names): (Vec<_>, Vec<_>) = match self.manifest {
            Some(Manifest { extensions, filenames, .. }) => (
                extensions.iter().map(String::as_str).collect(),
                filenames.iter().map(String::as_str).collect(),
            ),
            None => (known.to_vec(), catalog::filenames(self.id).to_vec()),
        };
        let files = extensions.iter().map(|own| format!(".{own}"));
        let files: Vec<_> = files.chain(names.into_iter().map(String::from)).collect();
        if !files.is_empty() {
            details.push(("Files", files.join(" ")));
        }
        let Some(manifest) = self.manifest else { return details };
        let servers = manifest.servers.iter().map(ServerProgram::line);
        let tests = manifest.tests.iter().map(|tests| tests.program.clone());
        let interpreter = manifest.interpreter.iter().map(|own| own.program.clone());
        let of_code = manifest.code.iter().flat_map(|code| code.programs.iter().cloned());
        let programs: Vec<_> = servers.chain(tests).chain(interpreter).chain(of_code).collect();
        if !programs.is_empty() {
            details.push(("Programs", programs.join(", ")));
        }
        let rights = manifest.code.as_ref().map_or_default(CodeFile::rights);
        if !rights.is_empty() {
            details.push(("Uses", rights.join(", ")));
        }
        details
    }
}

/// The columns after the names of the plugins.
struct Columns {
    /// The first cell of the kinds, if the window has space for them.
    kind: Option<usize>,
    installed: usize,
    /// Whether the version of a plugin from a file has the name of the file. The details have it too.
    has_files: bool,
    /// The first cell of the versions on GitHub. In a narrow window, they replace the installed ones.
    newest: usize,
    /// The width of the last column.
    space: usize,
}

impl Columns {
    fn new(entries: &[Entry<'_>], width: usize) -> Self {
        let widest = |head: &str, part: fn(&Entry<'_>) -> usize| {
            entries.iter().map(part).max().unwrap_or_default().max(length(head)) + GAP
        };
        let first = INDENT + widest("Plugin", |entry| length(entry.name));
        let kinds = widest("Kind", |entry| length(entry.kind));
        let columns = |has_kinds, has_files| {
            let installed = first + if has_kinds { kinds } else { 0 };
            let versions = if has_files {
                widest("Installed", |entry| length(&entry.installed()))
            } else {
                widest("Installed", |entry| length(entry.version()))
            };
            let newest = installed + versions;
            let space = width.saturating_sub(newest + 1);
            Self { kind: has_kinds.then_some(first), installed, has_files, newest, space }
        };
        let choices = [(true, true), (true, false), (false, true), (false, false)];
        let mut all =
            choices.map(|(has_kinds, has_files)| columns(has_kinds, has_files)).into_iter();
        all.find(|columns| columns.space >= NOTE).unwrap_or_else(|| {
            let columns = columns(false, false);
            let space = width.saturating_sub(columns.installed + 1).max(1);
            Self { newest: columns.installed, space, ..columns }
        })
    }

    /// Whether the installed versions are visible beside those on GitHub, or instead of them.
    const fn has_installed(&self, has_newest: bool) -> bool {
        !has_newest || self.installed < self.newest
    }

    fn head(&self, has_newest: bool) -> Line {
        let head = |cell, text| Piece::new(cell, text, Tone::Quiet);
        let mut pieces = vec![head(INDENT, "Plugin")];
        pieces.extend(self.kind.map(|cell| head(cell, "Kind")));
        pieces.extend(self.has_installed(has_newest).then(|| head(self.installed, "Installed")));
        pieces.extend(has_newest.then(|| head(self.newest, "On GitHub")));
        Line { pieces, item: None, strip: None }
    }

    fn pieces(
        &self,
        entry: &Entry<'_>,
        note: Option<&(String, Tone)>,
        has_newest: bool,
    ) -> Vec<Piece> {
        let tone = if entry.active.is_some() { Tone::Plain } else { Tone::Quiet };
        let mut pieces = vec![Piece::new(INDENT, entry.name, tone)];
        pieces.extend(self.kind.map(|cell| Piece::new(cell, entry.kind, Tone::Quiet)));
        if self.has_installed(has_newest || note.is_some()) {
            let text = if self.has_files { entry.installed() } else { entry.version().into() };
            pieces.push(Piece::new(self.installed, text, tone));
        }
        let note = note.map(|(text, tone)| Piece::new(self.newest, cut(text, self.space), *tone));
        pieces.extend(note);
        pieces
    }
}

/// Returns the kind of a plugin that is not in the catalog.
fn kind(manifest: &Manifest) -> &'static str {
    match manifest {
        Manifest { theme: Some(_), .. } => "theme",
        Manifest { mode_lines, .. } if !mode_lines.is_empty() => "mode line",
        Manifest { keys: Some(_), .. } => "key bindings",
        Manifest { grammars, .. } if !grammars.is_empty() => "language",
        _ => "",
    }
}

impl Editor {
    /// Returns the plugins of the catalog and all others that are active, by name.
    fn plugin_entries(&self) -> Vec<Entry<'_>> {
        let PluginList { newest, manifests, .. } = &self.plugin_list;
        let active = self.plugins.as_deref().unwrap_or_default();
        let ids: BTreeSet<_> = catalog::ALL
            .iter()
            .map(|known| known.id)
            .chain(active.iter().map(|plugin| plugin.id.as_str()))
            .collect();
        let entry = |id: &'_ str| {
            let active = active.iter().find(|plugin| plugin.id == id);
            let is_own = |own: &&Manifest| {
                own.id == id
                    && active.is_some_and(|active| own.version.to_string() == active.version)
            };
            let manifest = manifests.iter().find(is_own);
            let known = catalog::find(id);
            (active, manifest, known)
        };
        let mut entries: Vec<_> = ids
            .into_iter()
            .map(|id| {
                let (active, manifest, known) = entry(id);
                let name = manifest.map_or_else(|| catalog::name(id), |manifest| &manifest.name);
                Entry {
                    id,
                    name,
                    kind: known.map_or_else(|| manifest.map_or("", kind), |known| known.kind),
                    active,
                    manifest,
                    newest: newest.get(id),
                    is_downloading: self.downloading.iter().any(|own| own == id),
                }
            })
            .collect();
        entries.sort_by_cached_key(|entry| entry.name.to_lowercase());
        entries
    }

    /// Returns the lines with the keys, where a key table can have other ones.
    fn key_lines(&self) -> Vec<Line> {
        let own = KEYS.map(|(key, action)| (self.keys_in_view(key), action));
        let keys: Vec<_> = own.iter().map(|(keys, action)| (keys.as_str(), *action)).collect();
        keys::lines(&keys, self.plugin_list.width)
    }

    /// Returns the list. Each plugin has one line, and the columns have their places before the versions
    /// on GitHub arrive, so that nothing moves then.
    fn plugin_lines(&self) -> Vec<Line> {
        let entries = self.plugin_entries();
        let columns = Columns::new(&entries, self.plugin_list.width);
        let has_newest = !self.plugin_list.newest.is_empty();
        let mut lines = self.key_lines();
        lines.push(Line::default());
        lines.push(columns.head(has_newest));
        for entry in &entries {
            let note = entry.note();
            let item = self.plugin_list.ids.iter().position(|id| id == entry.id);
            let item = item.and_then(|item| u64::try_from(item).ok());
            let pieces = columns.pieces(entry, note.as_ref(), has_newest);
            lines.push(Line { pieces, item, strip: None });
            if self.plugin_list.open.contains(entry.id) {
                if let Some((text, _)) = note.filter(|(text, _)| length(text) > columns.space) {
                    lines.extend(self.detail_lines("GitHub", &text));
                }
                for (label, text) in entry.details() {
                    lines.extend(self.detail_lines(label, &text));
                }
                lines.extend(entry.manifest.map_or_default(|own| self.command_lines(own)));
            }
        }
        lines
    }

    /// Returns a detail as lines that fit into the window, with the label before the first one.
    fn detail_lines(&self, label: &str, text: &str) -> Vec<Line> {
        self.wrapped(DETAIL, text, Tone::Plain, vec![Piece::new(2 * INDENT, label, Tone::Quiet)])
    }

    /// Returns the commands of a plugin in columns with their keys and their help. In a narrow window,
    /// the help is below the name.
    fn command_lines(&self, manifest: &Manifest) -> Vec<Line> {
        let commands = || manifest.commands.iter();
        let keys = |command: &CodeCommand| command.keys.join(", ");
        let names = commands().map(|command| length(&command.name)).max().unwrap_or_default();
        let widest = commands().map(|command| length(&keys(command))).max().unwrap_or_default();
        let key_cell = DETAIL + names + 2;
        let help_cell = key_cell + if widest == 0 { 0 } else { widest + 2 };
        let is_wide = self.plugin_list.width >= help_cell + HELP;
        let lines = commands().enumerate().flat_map(|(index, command)| {
            let label = if index == 0 { "Commands" } else { "" };
            let before = vec![
                Piece::new(2 * INDENT, label, Tone::Quiet),
                Piece::new(DETAIL, &command.name, Tone::Plain),
                Piece::new(key_cell, keys(command), Tone::Plain),
            ];
            if is_wide {
                return self.wrapped(help_cell, &command.help, Tone::Plain, before);
            }
            let mut lines = vec![Line { pieces: before, item: None, strip: None }];
            lines.extend(self.wrapped(DETAIL + INDENT, &command.help, Tone::Plain, Vec::new()));
            lines
        });
        lines.collect()
    }

    /// Wraps a string into lines that start at a cell, with other pieces before its first line.
    fn wrapped(&self, cell: usize, text: &str, tone: Tone, mut before: Vec<Piece>) -> Vec<Line> {
        let rows = wrap(text, self.plugin_list.width.saturating_sub(cell + 1).max(LABEL));
        let line = |row| {
            let mut pieces = std::mem::take(&mut before);
            pieces.push(Piece::new(cell, row, tone));
            Line { pieces, item: None, strip: None }
        };
        rows.into_iter().map(line).collect()
    }

    /// Returns the width of the pane that shows the list, or would show it.
    fn plugin_list_width(&self) -> usize {
        let index = self.view(EDITOR, LIST);
        index.map_or_else(|| self.file_extent().cells, |index| self.width_of(index))
    }

    fn plugin_list_view(&mut self) -> PluginView {
        self.plugin_list.width = self.plugin_list_width();
        let ids: Vec<_> = self.plugin_entries().iter().map(|entry| entry.id.to_owned()).collect();
        let known = &mut self.plugin_list.ids;
        for id in ids {
            if !known.contains(&id) {
                known.push(id);
            }
        }
        let content = View {
            id: LIST,
            name: "*plugins*".into(),
            kind: String::new(),
            status: String::new(),
            is_unfinished: false,
            lines: self.plugin_lines(),
            input: None,
        };
        PluginView::new(EDITOR, "Plugins", content).0
    }

    /// Shows the list, and reads the manifests of the plugins for it.
    pub(super) fn list_plugins(&mut self) -> Vec<Effect> {
        let view = self.plugin_list_view();
        let first = self.key_lines().len() + 2;
        if let Some(folder) = self.folder().map(str::to_owned) {
            self.plugin_list.folder = Some(folder);
        }
        let index = if let Some(index) = self.view(EDITOR, LIST) {
            self.files[index].change_view(|old| *old = view);
            index
        } else {
            let mut file = File::of_view(view, "", self.plugin_list.width);
            file.go_to_cell(first, INDENT, self.size.0);
            self.files.push(file);
            self.files.len() - 1
        };
        self.in_pane = false;
        self.show(index);
        vec![Effect::Plugins(PluginJob::Contents)]
    }

    /// Writes the list again after a change of the plugins or of the width.
    pub(super) fn renew_plugin_list(&mut self) {
        if let Some(index) = self.view(EDITOR, LIST) {
            let view = self.plugin_list_view();
            self.files[index].change_view(|old| *old = view);
        }
    }

    /// Writes the list again if its pane has another width now.
    pub(super) fn fit_plugin_list(&mut self) {
        if self.plugin_list.width != self.plugin_list_width() {
            self.renew_plugin_list();
        }
    }

    pub(super) fn receive_manifests(&mut self, manifests: Vec<Manifest>) {
        self.plugin_list.manifests = manifests;
        self.renew_plugin_list();
    }

    /// Shows the releases that a check has found.
    pub(super) fn receive_newest(&mut self, newest: Vec<(String, Result<Newest, String>)>) {
        self.plugin_list.newest = newest.into_iter().collect();
        let entries = self.plugin_entries();
        let newer = entries.iter().filter(|entry| entry.is_outdated()).count();
        let failed = entries.iter().filter(|entry| matches!(entry.newest, Some(Err(_)))).count();
        let newer = match newer {
            0 if failed > 0 => None,
            0 => Some("Every plugin is up to date".into()),
            1 => Some("1 plugin has a newer version".into()),
            count => Some(format!("{count} plugins have newer versions")),
        };
        let failed =
            (failed > 0).then(|| format!("Could not check {failed} of {} plugins", entries.len()));
        self.message = newer.into_iter().chain(failed).collect::<Vec<_>>().join(". ");
        self.renew_plugin_list();
    }

    /// Whether the cursor is in the list.
    pub(super) fn lists_plugins(&self) -> bool {
        let view = self.file().plugin_view.as_deref();
        !self.in_pane && view.is_some_and(|view| view.plugin == EDITOR)
    }

    /// Returns the ID of the plugin at the cursor. A line of its details also belongs to it.
    fn plugin_here(&self) -> Option<&String> {
        let file = self.file();
        let view = file.plugin_view.as_deref().filter(|_| self.lists_plugins())?;
        let line = file.document.text().place(file.cursor()).line;
        let item = (0..=line).rev().find_map(|line| view.item(line))?;
        self.plugin_list.ids.get(usize::try_from(item).ok()?)
    }

    pub(super) fn active_plugin(&self, id: &str) -> Option<&PluginVersion> {
        self.plugins.iter().flatten().find(|plugin| plugin.id == id)
    }

    pub(super) fn run_for_plugins(&mut self, command: Command) -> Vec<Effect> {
        match command {
            Command::InstallPlugin => self.ask("Install plugin: ".into(), Purpose::InstallPlugin),
            Command::UpdatePlugins => return self.look_for_updates(),
            Command::RestorePlugin => {
                let label = "Restore the previous version of plugin: ";
                self.ask_for_active_plugin(label, Purpose::RestorePlugin);
            }
            Command::RemovePlugin => {
                self.ask_for_active_plugin("Remove plugin: ", Purpose::RemovePlugin);
            }
            Command::LoadPlugin => return self.ask_for_plugin_file(),
            Command::ListPlugins => return self.list_plugins(),
            _ => return self.run_in_plugins(command),
        }
        Vec::new()
    }

    /// Runs a command of the list.
    fn run_in_plugins(&mut self, command: Command) -> Vec<Effect> {
        if !self.lists_plugins() {
            self.message = "This command works only in *plugins*".into();
            return Vec::new();
        }
        if command == Command::PluginsCheck {
            self.message = "Checking GitHub for the versions of all plugins".into();
            return vec![Effect::Plugins(PluginJob::Download(Download::Look { all: true }))];
        }
        let Some(id) = self.plugin_here().cloned() else {
            self.message = "No plugin on this line".into();
            return Vec::new();
        };
        match command {
            Command::PluginsInstall => {
                let effects = self.install(id);
                self.renew_plugin_list();
                return effects;
            }
            Command::PluginsRemove => self.ask_to_remove(&id),
            Command::PluginsRestore => match self.active_plugin(&id) {
                Some(plugin) => return vec![Effect::Plugins(PluginJob::Restore(plugin.clone()))],
                None => self.message = self.not_installed(&id),
            },
            _ => {
                let has_details =
                    |entry: &Entry<'_>| entry.active.is_some() || !entry.details().is_empty();
                if !self.plugin_entries().iter().any(|own| own.id == id && has_details(own)) {
                    let name = self.name_of_plugin(&id);
                    self.message = format!("{name} has no details before it is installed");
                    return Vec::new();
                }
                let open = &mut self.plugin_list.open;
                if !open.remove(&id) {
                    open.insert(id);
                }
                self.renew_plugin_list();
            }
        }
        Vec::new()
    }

    fn not_installed(&self, id: &str) -> String {
        format!("The {} plugin is not installed", self.name_of_plugin(id))
    }

    pub(super) fn ask_to_remove(&mut self, id: &str) {
        let Some(plugin) = self.active_plugin(id) else {
            self.message = self.not_installed(id);
            return;
        };
        let source = plugin.file.as_ref().map_or_default(|file| format!(" from {file}"));
        let label = format!("Remove the {} plugin{source}? (y/n) ", self.name_of_plugin(id));
        self.ask(label, Purpose::ConfirmRemoval { id: id.to_owned() });
    }

    pub(super) fn remove_plugin(&self, id: &str) -> Vec<Effect> {
        let plugin = self.active_plugin(id).cloned();
        plugin.map(|plugin| Effect::Plugins(PluginJob::Remove(plugin))).into_iter().collect()
    }

    /// Opens the prompt for the file of a plugin. The input starts with the file at the cursor, if it can be one,
    /// or with the file of the loaded plugin there, so that RET loads it again. In the list, it otherwise
    /// starts with the folder of the file before the list.
    pub(super) fn ask_for_plugin_file(&mut self) -> Vec<Effect> {
        let label = "Load plugin: ";
        let listed = self.file().line_here().filter(|_| !self.in_pane).map(|line| &line.path);
        let listed =
            listed.filter(|path| [".wasm", ".tar.gz"].iter().any(|end| path.ends_with(end)));
        let loaded = self.plugin_here().and_then(|id| self.active_plugin(id)?.file.as_ref());
        let before = self.plugin_list.folder.as_ref().filter(|_| self.lists_plugins());
        let before = before.map(|folder| path::join(folder, ""));
        match listed.or(loaded).cloned().or(before) {
            Some(start) => {
                self.prompt = Some(Prompt::new(label.into(), start, Purpose::LoadPlugin));
                self.ask_for_names()
            }
            None => self.ask_in_folder(label, Purpose::LoadPlugin),
        }
    }

    pub(super) fn load_plugin(&mut self, typed: &str) -> Vec<Effect> {
        let file = path::from_prompt(self.folder(), typed);
        self.message = format!("Loading {file}");
        vec![Effect::Plugins(PluginJob::Load(file))]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::PLUGIN_LIST_KEYS;
    use crate::plugins::{Contents, PluginNews};
    use crate::releases::tests::release;

    fn plugin(id: &str, version: &str) -> PluginVersion {
        PluginVersion { id: id.into(), version: version.into(), ..PluginVersion::default() }
    }

    /// The last column for each plugin of the catalog.
    fn notes(editor: &Editor) -> Vec<Option<(String, Tone)>> {
        editor.plugin_entries().iter().map(Entry::note).collect()
    }

    #[test]
    fn the_page_explains_each_key() {
        for (key, _) in PLUGIN_LIST_KEYS {
            // TAB is the same as RET.
            assert!(*key == "TAB" || KEYS.iter().any(|(own, _)| own == key), "{key}");
        }
    }

    #[test]
    fn the_list_compares_the_versions_with_those_on_github() {
        let mut editor = Editor::default();
        editor.set_plugins(vec![plugin("python", "1.0.0"), plugin("rust", "1.0.0")]);
        assert!(notes(&editor).iter().all(Option::is_none), "a usual state has no text");
        let newest = |id: &str, version: &str| {
            (id.to_owned(), Ok(Newest { release: Some(release(id, version)), misfit: None }))
        };
        let misfit = Some("Go 2.0.0 requires plugin interface ^2".into());
        let found = catalog::ALL.iter().map(|known| match known.id {
            "adwaita" | "python" => newest(known.id, "1.0.0"),
            "rust" => newest("rust", "1.1.0"),
            "go" => ("go".into(), Ok(Newest { release: None, misfit: misfit.clone() })),
            id => (id.into(), Ok(Newest::default())),
        });
        let found = found.collect();
        editor.hear_plugins(PluginNews::Newest(found));
        assert_eq!(editor.message(), "1 plugin has a newer version");
        // The list is in the order of the names, and the catalog in the order of the IDs.
        let entries = editor.plugin_entries();
        let expected = entries.iter().map(|entry| match entry.id {
            "adwaita" | "python" => ("1.0.0", Tone::Quiet),
            "rust" => ("1.1.0", Tone::New),
            "go" => ("Go 2.0.0 requires plugin interface ^2", Tone::Quiet),
            _ => ("no release yet", Tone::Quiet),
        });
        let expected: Vec<_> = expected.map(|(text, tone)| Some((text.to_owned(), tone))).collect();
        assert_eq!(notes(&editor), expected);

        let rust = entries.iter().position(|entry| entry.id == "rust").unwrap();
        let plugins = vec![plugin("rust", "1.1.0")];
        let (contents, message) = (Contents::default(), "Updated".into());
        editor.hear_plugins(PluginNews::Active { plugins, contents, message });
        let note = |editor: &Editor| notes(editor)[rust].clone();
        assert_eq!(note(&editor), Some(("1.1.0".into(), Tone::Quiet)));
        let failed = vec![("rust".into(), Err("GitHub returned HTTP error 500".into()))];
        editor.hear_plugins(PluginNews::Newest(failed));
        assert_eq!(note(&editor), Some(("GitHub returned HTTP error 500".into(), Tone::Quiet)));
        let count = catalog::ALL.len();
        assert_eq!(editor.message(), format!("Could not check 1 of {count} plugins"));
    }
}
