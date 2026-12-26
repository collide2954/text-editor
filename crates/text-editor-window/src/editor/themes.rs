use std::sync::Arc;

use text_editor_plugin::{ModeLineFile, ThemeFile};

use super::prompts::{Prompt, Purpose};
use super::{Editor, Effect};
use crate::plugins::{ModeLinePlugin, PluginFile, PluginJob, Theme};

/// The name of the look without a plugin in a prompt.
pub(super) const PLAIN: &str = "plain";

/// The plugins that can draw one part of the window or replace its keys, and the selected one.
#[derive(Debug)]
pub(super) struct Looks<T> {
    /// The selected plugin, or `None` for the look without one.
    pub(super) own: Option<PluginFile<T>>,
    /// The active plugins with this part, as far as they are known.
    all: Vec<PluginFile<T>>,
}

impl<T> Default for Looks<T> {
    fn default() -> Self {
        Self { own: None, all: Vec::new() }
    }
}

impl<T: Clone> Looks<T> {
    pub(super) fn set(&mut self, own: Option<PluginFile<T>>) {
        self.all = own.iter().cloned().collect();
        self.own = own;
    }

    /// Replaces the list. The selected plugin can have a new version, or it can be gone.
    pub(super) fn receive(&mut self, all: Vec<PluginFile<T>>) {
        if let Some(own) = &self.own {
            self.own = all.iter().find(|new| new.id == own.id).cloned();
        }
        self.all = all;
    }

    /// Returns the plugins that match an input, where `None` is the look without one. The selected
    /// one comes first, so that a prompt opens without a change.
    pub(super) fn fitting(&self, input: &str) -> Vec<Option<&PluginFile<T>>> {
        let input = input.trim().to_lowercase();
        let id = |look: Option<&PluginFile<T>>| look.map_or(PLAIN, |look| &look.id).to_owned();
        let own = id(self.own.as_ref());
        let mut fitting: Vec<_> = [None].into_iter().chain(self.all.iter().map(Some)).collect();
        fitting.retain(|look| id(*look).contains(&input));
        fitting.sort_by_key(|look| (!id(*look).starts_with(&input), id(*look) != own));
        fitting
    }

    /// Returns the selected plugin. While its prompt waits for an answer, this is the selected
    /// completion, so that the window shows it.
    fn shown(&self, prompt: Option<&Prompt>) -> Option<&PluginFile<T>> {
        let shown =
            prompt.and_then(|prompt| self.fitting(&prompt.input).get(prompt.chosen()).copied());
        shown.unwrap_or(self.own.as_ref())
    }

    pub(super) fn keep(&mut self, id: Option<&str>) {
        self.own = id.and_then(|id| self.all.iter().find(|look| look.id == id).cloned());
    }
}

impl Editor {
    /// Sets the theme of the window, or the look without one.
    pub fn set_theme(&mut self, theme: Option<Theme>) {
        self.themes.set(theme);
    }

    /// Returns the theme of the window, or the one that `select-theme` shows.
    pub fn theme(&self) -> Option<&Theme> {
        self.themes.shown(self.prompt_of(&Purpose::SelectTheme))
    }

    /// Sets the mode line of a plugin, or the one of Emacs.
    pub fn set_mode_line(&mut self, mode_line: Option<ModeLinePlugin>) {
        self.mode_lines.set(mode_line);
    }

    /// Returns the mode line of a plugin, or the one that `select-mode-line` shows.
    pub fn mode_line(&self) -> Option<&ModeLinePlugin> {
        self.mode_lines.shown(self.prompt_of(&Purpose::SelectModeLine))
    }

    fn prompt_of(&self, purpose: &Purpose) -> Option<&Prompt> {
        self.prompt.as_ref().filter(|prompt| prompt.purpose == *purpose)
    }

    pub(super) fn receive_looks(&mut self, themes: Vec<Theme>, mode_lines: Vec<ModeLinePlugin>) {
        self.themes.receive(themes);
        self.mode_lines.receive(mode_lines);
    }

    /// Opens the prompt with the known plugins, and reads the list again. Another window can have
    /// installed one.
    pub(super) fn ask_for_look(&mut self, label: &str, purpose: Purpose) -> Vec<Effect> {
        self.ask(label.into(), purpose);
        vec![Effect::Plugins(PluginJob::Contents)]
    }

    /// Keeps the theme that was selected in the prompt, also for the next start.
    pub(super) fn keep_theme(&mut self, id: Option<String>) -> Vec<Effect> {
        self.themes.keep(id.as_deref());
        vec![Effect::Plugins(PluginJob::KeepTheme(id))]
    }

    /// Keeps the mode line that was selected in the prompt, also for the next start.
    pub(super) fn keep_mode_line(&mut self, id: Option<String>) -> Vec<Effect> {
        self.mode_lines.keep(id.as_deref());
        vec![Effect::Plugins(PluginJob::KeepModeLine(id))]
    }
}

pub(super) type Themes = Looks<ThemeFile>;
pub(super) type ModeLines = Looks<Arc<ModeLineFile>>;
