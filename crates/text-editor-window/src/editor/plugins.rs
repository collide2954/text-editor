use text_editor_plugin::is_id;
use text_editor_protocol::{Answer, Call, PluginVersion, Problem};

use super::{Editor, Effect, Purpose, Waiting, explain};
use crate::catalog::{self, Known};
use crate::plugins::{Download, PluginJob, PluginNews};
use crate::question::Question;

impl Editor {
    /// Takes the plugins that are active from now on, and tells the host. Before the first time, the
    /// editor offers none.
    pub fn set_plugins(&mut self, plugins: Vec<PluginVersion>) -> Vec<Effect> {
        let find = |plugins: &[PluginVersion], id: &str| {
            plugins.iter().find(|plugin| plugin.id == id).cloned()
        };
        let before = self.plugins.take().unwrap_or_default();
        // The host asks again about the program of a new version.
        self.asking.retain(|question| match question {
            Question::Install { id, .. } => find(&plugins, id).is_none(),
            Question::Update { release, old, .. } => {
                find(&plugins, &release.id).is_some_and(|plugin| plugin.version == *old)
            }
            Question::Run { plugin, .. } => find(&before, plugin) == find(&plugins, plugin),
        });
        self.plugins = Some(plugins.clone());
        vec![self.send(Call::Plugins { active: plugins }, Waiting::Plugins)]
    }

    /// Hands over the packages that the host lacks.
    pub(super) fn receive_lacking(&mut self, result: Result<Answer, Problem>) -> Vec<Effect> {
        match result {
            // What this window no longer has is of no use to the host either.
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

    /// Takes what the thread with the plugins has to say.
    pub fn hear_plugins(&mut self, news: PluginNews) -> Vec<Effect> {
        match news {
            PluginNews::Active { plugins, message } => {
                self.downloading.clear();
                self.message = message;
                return self.set_plugins(plugins);
            }
            PluginNews::Package(bytes) => {
                return vec![self.send(Call::Package { bytes }, Waiting::Nothing)];
            }
            PluginNews::Newer { plugins, releases, message } => {
                self.message = message;
                let is_other = self.plugins.as_ref() != Some(&plugins);
                let effects = if is_other { self.set_plugins(plugins) } else { Vec::new() };
                self.asking.retain(|question| !matches!(question, Question::Update { .. }));
                for (release, old) in releases {
                    let name = catalog::name(&release.id).to_owned();
                    self.raise(Question::Update { release, name, old });
                }
                return effects;
            }
            PluginNews::Failed(message) => {
                self.downloading.clear();
                self.message = message;
            }
        }
        Vec::new()
    }

    /// Asks about the plugin for a file that was opened.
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
        self.message = "Looking for new versions of the plugins".into();
        vec![Effect::Plugins(PluginJob::Download(Download::Look))]
    }

    pub(super) fn ask_for_active_plugin(&mut self) {
        if self.plugins.as_ref().is_none_or(Vec::is_empty) {
            self.message = "No plugin is installed".into();
        } else {
            self.ask("Go back to the last version of plugin: ".into(), Purpose::RestorePlugin);
        }
    }

    /// The identifiers of the plugins that a prompt offers, with what the user reads beside them.
    pub(super) fn plugin_choices(&self, purpose: &Purpose, input: &str) -> Vec<(String, String)> {
        let active = self.plugins.as_deref().unwrap_or_default();
        let version =
            |id: &str| active.iter().find(|plugin| plugin.id == id).map(|own| own.version.clone());
        let mut found: Vec<_> = match purpose {
            Purpose::InstallPlugin => {
                let detail = |known: &Known| match version(known.id) {
                    Some(version) => format!("{version} is installed"),
                    None => format!(".{}", known.extensions.join(" .")),
                };
                catalog::ALL.iter().map(|known| (known.id.to_owned(), detail(known))).collect()
            }
            Purpose::RestorePlugin => {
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

    /// Starts what the user wants with the plugin that a prompt has named.
    pub(super) fn choose_plugin(&mut self, purpose: &Purpose, input: &str) -> Vec<Effect> {
        let first = self.plugin_choices(purpose, input).into_iter().next().map(|(id, _)| id);
        match (purpose, first) {
            (Purpose::RestorePlugin, Some(id)) => {
                let plugin = self.plugins.iter().flatten().find(|plugin| plugin.id == id);
                let job = |plugin: &PluginVersion| PluginJob::Restore(plugin.clone());
                plugin.map(|plugin| Effect::Plugins(job(plugin))).into_iter().collect()
            }
            (_, Some(id)) => self.install(id),
            // A plugin can be newer than this editor.
            (Purpose::InstallPlugin, None) if is_id(input) => self.install(input.into()),
            _ => {
                self.message = format!("No plugin matches {input}");
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use text_editor_protocol::Event;

    use super::*;
    use crate::releases::tests::release;

    fn active(version: &str) -> Vec<PluginVersion> {
        vec![PluginVersion { id: "a".into(), version: version.into(), sha256: [0; 32] }]
    }

    fn with_questions() -> Editor {
        let mut editor = Editor::default();
        editor.set_plugins(active("1.0.0"));
        let (plugin, name, program) = ("a".into(), "A".into(), "b".into());
        editor.hear(Event::Asks { plugin, name, program });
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
