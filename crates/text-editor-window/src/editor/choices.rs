//! The prompts in which the user selects one of the choices of a plugin.

use text_editor_interface::text::plain_name;
use text_editor_interface::{Answer, Choice, Form, QuestionId, ToPlugin};

use super::prompts::{Prompt, Purpose};
use super::symbols::Query;
use super::{Editor, Effect};

/// The choices of a question, with the names as the plugin has sent them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choices {
    pub plugin: String,
    pub question: QuestionId,
    pub list: Vec<Choice>,
    /// The search of the plugin for the input, unless the list is complete.
    pub query: Option<Query>,
}

/// Whether two choices have the same name, so that an answer could mean both.
fn has_same_names(choices: &[Choice]) -> bool {
    let mut names: Vec<_> = choices.iter().map(|choice| &choice.name).collect();
    names.sort_unstable();
    names.windows(2).any(|two| two[0] == two[1])
}

/// Returns a choice without the characters that would move the rest of its row.
fn shown(choice: Choice) -> Choice {
    Choice { detail: plain_name(&choice.detail), help: plain_name(&choice.help), ..choice }
}

impl Choices {
    /// Returns the purpose of the prompt for a question of a plugin, or `None` if its choices are not
    /// valid.
    pub fn purpose(plugin: &str, question: QuestionId, form: Form) -> Option<Purpose> {
        let plugin = plugin.to_owned();
        let (list, query) = match form {
            Form::Choice { choices } if has_same_names(&choices) => return None,
            Form::Choice { choices } => (choices, None),
            Form::Search => (Vec::new(), Some(Query::default())),
            form => return Some(Purpose::Plugin { plugin, question, form }),
        };
        let list = list.into_iter().map(shown).collect();
        Some(Purpose::Choose(Self { plugin, question, list, query }))
    }
}

impl Editor {
    /// Sends the input of the prompt to the plugin that searches for it, if the input has changed.
    pub(super) fn ask_for_choices(&mut self) -> Option<Effect> {
        let Prompt { input, purpose: Purpose::Choose(choices), .. } = self.prompt.as_mut()? else {
            return None;
        };
        if !choices.query.as_mut()?.read(input)? {
            choices.list.clear();
            return None;
        }
        let (plugin, question, text) = (choices.plugin.clone(), choices.question, input.clone());
        self.tell_plugin(&plugin, ToPlugin::Typed { question, text })
    }

    /// Shows the choices that a plugin has found for the input. If the user has already selected one of
    /// the earlier choices, it stays selected.
    pub(super) fn receive_choices(
        &mut self,
        plugin: &str,
        question: QuestionId,
        text: &str,
        found: Vec<Choice>,
        problem: &str,
    ) -> Vec<Effect> {
        if has_same_names(&found) {
            return self.end_wrong_plugin(plugin);
        }
        let chosen = self.chosen_name();
        let Some(Prompt { purpose: Purpose::Choose(choices), .. }) = &mut self.prompt else {
            return Vec::new();
        };
        let query = choices.query.as_mut();
        let is_own = choices.plugin == plugin && choices.question == question;
        let Some(is_accepted) =
            query.filter(|_| is_own).and_then(|query| query.receive(text, plain_name(problem)))
        else {
            return Vec::new();
        };
        choices.list = found.into_iter().map(shown).collect();
        let same = choices.list.iter().position(|choice| Some(&choice.name) == chosen.as_ref());
        self.choose_at(same.unwrap_or(0));
        if is_accepted { self.with_completions(Self::finish_prompt) } else { Vec::new() }
    }

    /// Returns the name of the choice that the user has moved to.
    fn chosen_name(&self) -> Option<String> {
        let prompt = self.prompt.as_ref().filter(|prompt| prompt.chosen() > 0)?;
        let Purpose::Choose(choices) = &prompt.purpose else { return None };
        Some(choices.list[self.chosen_index()?].name.clone())
    }

    /// Sends the choice to the plugin that has asked.
    pub(super) fn answer_choice(&mut self, purpose: Purpose, index: usize) -> Vec<Effect> {
        let Purpose::Choose(Choices { plugin, question, mut list, .. }) = purpose else {
            return Vec::new();
        };
        let answer = Answer::Text(list.swap_remove(index).name);
        self.answer_plugin(&plugin, question, Some(answer))
    }

    /// Cancels the question of a plugin after an input that no choice matches.
    pub(super) fn refuse_choice(&mut self, choices: &Choices, input: &str) -> Vec<Effect> {
        self.message = format!("No choice matches {input}");
        self.answer_plugin(&choices.plugin, choices.question, None)
    }
}
