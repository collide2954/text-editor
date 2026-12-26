use text_editor_protocol::{Answer, Call, Problem, Symbol};

use super::places::{Place, Places, located};
use super::prompts::{Prompt, Purpose};
use super::{Editor, Effect, Here, Lookup, Revisions, Waiting, explain};

/// The state of a search that the language server repeats for each new input.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// The input of the last request.
    text: String,
    /// The response to the last request is missing, so the list is from an earlier one.
    is_pending: bool,
    /// `RET` was pressed before the response arrived.
    is_accepted: bool,
    /// The reason why the last request failed, or an empty string.
    pub problem: String,
}

impl Query {
    /// Whether a name is in the list for an input. The server decides that for the last input. For
    /// a list from an earlier one, the name needs the characters of the input in their order.
    pub fn fits(&self, name: &str) -> bool {
        let mut rest = name.chars().flat_map(char::to_lowercase);
        let mut wanted = self.text.chars().filter(|letter| !letter.is_whitespace());
        !self.is_pending
            || wanted.all(|letter| letter.to_lowercase().all(|one| rest.any(|other| other == one)))
    }

    /// Reads the input of the prompt. Returns `None` if it has not changed, and otherwise whether it
    /// needs a search. A blank input gets no results.
    pub fn read(&mut self, input: &str) -> Option<bool> {
        if self.text == input {
            return None;
        }
        let is_pending = !input.trim().is_empty();
        *self = Self { text: input.to_owned(), is_pending, ..Self::default() };
        Some(is_pending)
    }

    /// Reads the end of the search for an input. Returns `None` if the input has changed since then, and
    /// otherwise whether `RET` was pressed before.
    pub fn receive(&mut self, text: &str, problem: String) -> Option<bool> {
        if self.text != text {
            return None;
        }
        (self.is_pending, self.problem) = (false, problem);
        Some(std::mem::take(&mut self.is_accepted))
    }

    /// Whether the search has a result for the input, even an empty one.
    pub const fn is_done(&self) -> bool {
        !self.is_pending && !self.text.is_empty()
    }
}

impl Editor {
    pub(super) fn ask_for_symbols(&mut self) -> Vec<Effect> {
        let Some(here) = self.here() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let lookup = Lookup::Symbols { here, revisions: self.revisions() };
        vec![self.send(Call::Symbols { file: here.file }, Waiting::Lookup(lookup))]
    }

    /// Lists the symbols of the file, and selects the last one that starts before the cursor or on
    /// its line.
    pub(super) fn receive_symbols(
        &mut self,
        here: Here,
        revisions: Revisions,
        result: Result<Answer, Problem>,
    ) {
        if self.here() != Some(here) || self.prompt.is_some() {
            return;
        }
        let symbols = match result {
            Ok(Answer::Symbols { symbols, .. }) => symbols,
            Ok(_) => Vec::new(),
            Err(problem) => {
                self.message = explain(&problem);
                return;
            }
        };
        if symbols.is_empty() {
            self.message = "No symbols found".into();
            return;
        }
        let own = self.document().text().place(here.position).line;
        let current = symbols.iter().rposition(|symbol| symbol.line <= own).unwrap_or(0);
        let place = |symbol: Symbol| Place {
            detail: about(&symbol),
            help: String::new(),
            name: symbol.name,
            spot: symbol.spot,
        };
        let list = symbols.into_iter().map(place).collect();
        let places = Places { here, revisions, noun: "symbol", list, query: None };
        self.list_places("Symbol: ", places, current);
    }

    /// Opens the prompt for a search in the symbols of the project.
    pub(super) fn search_symbols(&mut self) {
        let Some(here) = self.here() else {
            self.message = "No file is open".into();
            return;
        };
        let (revisions, query) = (self.revisions(), Some(Query::default()));
        let places = Places { here, revisions, noun: "symbol", list: Vec::new(), query };
        self.ask("Symbol in project: ".into(), Purpose::Visit(places));
    }

    /// Requests the symbols or the choices for the input of the prompt, if the input has changed.
    pub(super) fn ask_for_matches(&mut self) -> Vec<Effect> {
        if let Some(effect) = self.ask_for_choices() {
            return vec![effect];
        }
        let Some((places, input)) = self.prompt.as_mut().and_then(Prompt::searched) else {
            return Vec::new();
        };
        let Places { here, list, query: Some(query), .. } = places else { return Vec::new() };
        let (file, text) = (here.file, input.clone());
        match query.read(input) {
            Some(true) => {}
            Some(false) => {
                list.clear();
                return Vec::new();
            }
            None => return Vec::new(),
        }
        let call = Call::ProjectSymbols { file, query: text.clone() };
        let lookup = Lookup::ProjectSymbols { query: text, revisions: self.revisions() };
        vec![self.send(call, Waiting::Lookup(lookup))]
    }

    /// Shows the results for the input of the prompt. If the user has already selected one of the
    /// earlier results, it stays selected.
    pub(super) fn receive_matches(
        &mut self,
        text: &str,
        revisions: Revisions,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let has_moved = self.prompt.as_ref().is_some_and(|prompt| prompt.chosen() > 0);
        let chosen = self.chosen_spot().filter(|_| has_moved);
        let Some((places, _)) = self.prompt.as_mut().and_then(Prompt::searched) else {
            return Vec::new();
        };
        let mut problem = String::new();
        let list = match result {
            Ok(Answer::Symbols { root, symbols }) => {
                let place = |symbol: Symbol| Place {
                    detail: about(&symbol),
                    help: located(Some(&root), &symbol.spot.path, symbol.line),
                    name: symbol.name,
                    spot: symbol.spot,
                };
                symbols.into_iter().map(place).collect()
            }
            Ok(_) => Vec::new(),
            Err(reason) => {
                problem = explain(&reason);
                Vec::new()
            }
        };
        let query = places.query.as_mut();
        let Some(is_accepted) = query.and_then(|query| query.receive(text, problem)) else {
            return Vec::new();
        };
        (places.revisions, places.list) = (revisions, list);
        let same = places.list.iter().position(|place| Some(&place.spot) == chosen.as_ref());
        self.choose_at(same.unwrap_or(0));
        if is_accepted { self.with_completions(Self::finish_prompt) } else { Vec::new() }
    }

    /// Whether `RET` has to wait, because the response for the input is missing and no earlier
    /// result fits. The prompt then closes with the response, unless the input changes first.
    pub(super) fn waits_for_matches(&mut self) -> bool {
        let has_none = !self.has_choice();
        let query = self.prompt.as_mut().and_then(Prompt::query_mut);
        let Some(query) = query.filter(|query| query.is_pending && has_none) else { return false };
        query.is_accepted = true;
        true
    }
}

/// Returns the kind of a symbol and the name of the symbol around it.
fn about(Symbol { kind, container, .. }: &Symbol) -> String {
    match (kind.is_empty(), container.is_empty()) {
        (_, true) => kind.clone(),
        (true, false) => format!("in {container}"),
        (false, false) => format!("{kind} in {container}"),
    }
}
