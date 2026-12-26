use super::prompts::Purpose;
use super::{Editor, Effect};
use crate::plugins::{PluginJob, Theme};

/// The name of the look without a theme in the prompt.
pub(super) const PLAIN: &str = "plain";

impl Editor {
    /// Sets the theme of the window, or the look without one.
    pub fn set_theme(&mut self, theme: Option<Theme>) {
        self.themes = theme.iter().cloned().collect();
        self.theme = theme;
    }

    /// Returns the theme of the window. While `select-theme` waits for an answer, this is the
    /// selected completion, so that the window shows it.
    pub fn theme(&self) -> Option<&Theme> {
        let prompt = self.prompt.as_ref().filter(|prompt| prompt.purpose == Purpose::SelectTheme);
        let shown =
            prompt.and_then(|prompt| self.themes_for(&prompt.input).get(prompt.chosen()).copied());
        shown.unwrap_or(self.theme.as_ref())
    }

    /// Replaces the list of the installed themes. The theme of the window can have a new version,
    /// or its plugin can be gone.
    pub(super) fn receive_themes(&mut self, themes: Vec<Theme>) {
        if let Some(theme) = &self.theme {
            self.theme = themes.iter().find(|new| new.id == theme.id).cloned();
        }
        self.themes = themes;
    }

    /// Opens the prompt with the known themes, and reads the list again. Another window can have
    /// installed a theme.
    pub(super) fn ask_for_theme(&mut self) -> Vec<Effect> {
        self.ask("Theme: ".into(), Purpose::SelectTheme);
        vec![Effect::Plugins(PluginJob::Contents)]
    }

    /// Returns the themes that match the input of the prompt, where `None` is the look without a
    /// theme. The theme of the window comes first, so that the prompt opens without a change.
    pub(super) fn themes_for(&self, input: &str) -> Vec<Option<&Theme>> {
        let input = input.trim().to_lowercase();
        let id = |theme: Option<&Theme>| theme.map_or(PLAIN, |theme| &theme.id).to_owned();
        let own = id(self.theme.as_ref());
        let mut themes: Vec<_> = [None].into_iter().chain(self.themes.iter().map(Some)).collect();
        themes.retain(|theme| id(*theme).contains(&input));
        themes.sort_by_key(|theme| (!id(*theme).starts_with(&input), id(*theme) != own));
        themes
    }

    /// Keeps the theme that was selected in the prompt, also for the next start.
    pub(super) fn keep_theme(&mut self, id: Option<String>) -> Vec<Effect> {
        let find = |id: &String| self.themes.iter().find(|theme| theme.id == *id).cloned();
        self.theme = id.as_ref().and_then(find);
        vec![Effect::Plugins(PluginJob::KeepTheme(id))]
    }
}
