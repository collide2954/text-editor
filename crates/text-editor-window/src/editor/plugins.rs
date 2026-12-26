use text_editor_plugin::is_id;
use text_editor_protocol::{Answer, Call, PluginVersion, Problem};

use super::prompts::Purpose;
use super::{Editor, Effect, Waiting, explain};
use crate::catalog::{self, Known};
use crate::plugins::{Contents, Download, PluginJob, PluginNews};
use crate::question::Question;

impl Editor {
    /// Replaces the list of active plugins, and sends it to the host. Before the first call, the
    /// editor does not offer to install a plugin.
    pub fn set_plugins(&mut self, plugins: Vec<PluginVersion>) -> Vec<Effect> {
        let find = |plugins: &[PluginVersion], id: &str| {
            plugins.iter().find(|plugin| plugin.id == id).cloned()
        };
        let before = self.plugins.take().unwrap_or_default();
        // The host sends a new question about the program of a new plugin version.
        self.asking.retain(|question| match question {
            Question::Install { id, .. } => find(&plugins, id).is_none(),
            Question::Update { release, old, .. } => {
                find(&plugins, &release.id).is_some_and(|plugin| plugin.version == *old)
            }
            Question::Run { plugin, .. } | Question::Rights { plugin, .. } => {
                find(&before, plugin) == find(&plugins, plugin)
            }
            Question::Trust { .. } | Question::Recover { .. } => true,
        });
        self.plugins = Some(plugins.clone());
        let mut effects = self.stop_replaced(&before);
        effects.push(self.send(Call::Plugins { active: plugins }, Waiting::Plugins));
        effects
    }

    /// Starts a job for each package that is missing on the host, to read it.
    pub(super) fn receive_lacking(&mut self, result: Result<Answer, Problem>) -> Vec<Effect> {
        match result {
            // The host does not need a package that is no longer active in this window.
            Ok(Answer::Lacking(hashes)) => {
                let active = self.plugins.iter().flatten();
                let lacking = active.filter(|plugin| hashes.contains(&plugin.sha256));
                lacking.map(|plugin| Effect::Plugins(PluginJob::Read(plugin.clone()))).collect()
            }
            Ok(_) => Vec::new(),
            Err(problem) => {
                self.message = explain(&problem);
                Vec::new()
            }
        }
    }

    /// Handles a message from the plugin threads.
    pub fn hear_plugins(&mut self, news: PluginNews) -> Vec<Effect> {
        match news {
            PluginNews::Contents(contents) => self.receive_contents(contents),
            PluginNews::Active { plugins, contents, message } => {
                self.downloading.clear();
                let effects = self.set_plugins(plugins);
                self.receive_contents(contents);
                self.message = message;
                return effects;
            }
            PluginNews::Package(bytes) => {
                return vec![self.send(Call::Package { bytes }, Waiting::Nothing)];
            }
            PluginNews::Newer { plugins, releases, message } => {
                let is_other = self.plugins.as_ref() != Some(&plugins);
                let mut effects = Vec::new();
                if is_other {
                    effects = self.set_plugins(plugins);
                    effects.push(Effect::Plugins(PluginJob::Contents));
                }
                self.message = message;
                self.asking.retain(|question| !matches!(question, Question::Update { .. }));
                for (release, old) in releases {
                    let name = catalog::name(&release.id).to_owned();
                    self.raise(Question::Update { release, name, old });
                }
                return effects;
            }
            PluginNews::Newest(found) => self.receive_newest(found),
            PluginNews::Failed(message) => {
                self.downloading.clear();
                self.renew_plugin_list();
                self.message = message;
            }
        }
        Vec::new()
    }

    fn receive_contents(&mut self, contents: Contents) {
        let Contents { themes, keys, code, manifests, mode_lines } = contents;
        self.receive_looks(themes, mode_lines);
        self.receive_key_tables(keys);
        self.receive_commands(code);
        self.positions = manifests.iter().filter_map(|own| own.position.clone()).collect();
        if let Some(terminal) = &mut self.terminal {
            terminal.find_links(&self.positions);
        }
        self.receive_manifests(manifests);
    }

    /// Offers to install the plugin for a file name, unless it is active or being downloaded.
    pub(super) fn offer(&mut self, name: &str) {
        let Some(Known { id, name, .. }) = catalog::for_file(name) else { return };
        let Some(plugins) = &self.plugins else { return };
        if plugins.iter().all(|plugin| plugin.id != id) && !self.downloading.contains(&id.into()) {
            self.raise(Question::Install { id: id.into(), name: name.into() });
        }
    }

    pub(super) fn install(&mut self, id: String) -> Vec<Effect> {
        let is_other = |question: &Question| !matches!(question, Question::Install { id: own, .. } if *own == id);
        self.asking.retain(is_other);
        self.message = format!("Downloading the {} plugin", catalog::name(&id));
        self.downloading.push(id.clone());
        vec![Effect::Plugins(PluginJob::Download(Download::Install { id }))]
    }

    pub(super) fn look_for_updates(&mut self) -> Vec<Effect> {
        self.message = "Checking for new plugin versions".into();
        vec![Effect::Plugins(PluginJob::Download(Download::Look { all: false }))]
    }

    pub(super) fn ask_for_active_plugin(&mut self, label: &str, purpose: Purpose) {
        if self.plugins.as_ref().is_none_or(Vec::is_empty) {
            self.message = "No plugin is installed".into();
        } else {
            self.ask(label.into(), purpose);
        }
    }

    /// Returns the IDs of the plugins that match the input of a prompt, each with a short detail.
    pub(super) fn plugin_choices(&self, purpose: &Purpose, input: &str) -> Vec<(String, String)> {
        let active = self.plugins.as_deref().unwrap_or_default();
        let version =
            |id: &str| active.iter().find(|plugin| plugin.id == id).map(|own| own.version.clone());
        let mut found: Vec<_> = match purpose {
            Purpose::InstallPlugin => {
                let detail = |known: &Known| match version(known.id) {
                    Some(version) => format!("{version} is installed"),
                    None if known.extensions.is_empty() => known.kind.into(),
                    None => format!(".{}", known.extensions.join(" .")),
                };
                catalog::ALL.iter().map(|known| (known.id.to_owned(), detail(known))).collect()
            }
            Purpose::RestorePlugin | Purpose::RemovePlugin => {
                active.iter().map(|plugin| (plugin.id.clone(), plugin.version.clone())).collect()
            }
            _ => Vec::new(),
        };
        let input = input.trim().to_lowercase();
        found.retain(|(id, _)| {
            id.contains(&input) || catalog::name(id).to_lowercase().contains(&input)
        });
        found.sort_by_key(|(id, _)| (*id != input, !id.starts_with(&input)));
        found
    }

    /// Installs the plugin that was selected in a prompt, removes it, or restores its previous
    /// version.
    pub(super) fn choose_plugin(&mut self, purpose: &Purpose, id: &str) -> Vec<Effect> {
        match purpose {
            Purpose::InstallPlugin => return self.install(id.into()),
            Purpose::RemovePlugin => {
                self.ask_to_remove(id);
                return Vec::new();
            }
            _ => {}
        }
        let plugin = self.plugins.iter().flatten().find(|plugin| plugin.id == id);
        let job = |plugin: &PluginVersion| PluginJob::Restore(plugin.clone());
        plugin.map(|plugin| Effect::Plugins(job(plugin))).into_iter().collect()
    }

    /// Installs a plugin that is not in the catalog, because it can be newer than this editor.
    pub(super) fn install_unknown(&mut self, id: &str) -> Vec<Effect> {
        if is_id(id) {
            return self.install(id.into());
        }
        self.message = format!("No plugin matches {id}");
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use text_editor_protocol::Event;

    use super::*;
    use crate::releases::tests::release;

    fn active(version: &str) -> Vec<PluginVersion> {
        vec![PluginVersion { id: "a".into(), version: version.into(), sha256: [0; 32], file: None }]
    }

    fn with_questions() -> Editor {
        let mut editor = Editor::default();
        editor.set_plugins(active("1.0.0"));
        let (plugin, name, programs) = ("a".into(), "A".into(), vec!["b".into()]);
        editor.hear(Event::Asks { plugin, name, programs });
        let releases = vec![(release("a", "1.1.0"), "1.0.0".into())];
        let (plugins, message) = (active("1.0.0"), String::new());
        editor.hear_plugins(PluginNews::Newer { plugins, releases, message });
        editor
    }

    #[test]
    fn the_questions_of_an_old_version_go_with_it() {
        let mut editor = with_questions();
        editor.set_plugins(active("1.0.0"));
        assert_eq!(editor.asking.len(), 2);
        editor.set_plugins(active("1.1.0"));
        assert!(editor.asking.is_empty());
    }
}
