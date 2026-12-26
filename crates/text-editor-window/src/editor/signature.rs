use std::ops::Range;

use text_editor_protocol::{Answer, Call, FileId, Problem, Signature};
use text_editor_text::Arguments;

use super::{Editor, Effect, Lookup, Waiting};

/// Number of characters before the opening parenthesis that identify a call.
const NAME: usize = 40;

/// The argument of a call at the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Argument {
    file: FileId,
    pub place: Arguments,
    /// The end of the code before the opening parenthesis, which contains the name of the function.
    name: String,
}

impl Editor {
    /// Returns the argument at the cursor, or at the start of a selected tab stop.
    fn argument_here(&self) -> Option<Argument> {
        let file = self.file();
        let selections = file.document.selections();
        let selection = selections.primary();
        if self.in_pane || selections.len() != 1 || !(selection.is_empty() || self.places.is_some())
        {
            return None;
        }
        let place = file.arguments_at(selection.range().start)?;
        let name = file.document.text().slice(place.start.saturating_sub(NAME)..place.start);
        Some(Argument { file: file.id()?, place, name })
    }

    /// Whether the cursor is in a call whose signature the host has not sent yet.
    pub(super) fn lacks_signature(&self) -> bool {
        let is_known = |argument| self.signature.as_ref().is_some_and(|(own, _)| *own == argument);
        self.argument_here().is_some_and(|argument| !is_known(argument))
    }

    /// Requests the signature after a typed character that starts or ends an argument.
    pub(super) fn sign_typed(&mut self, character: char) -> Option<Effect> {
        if character == '(' {
            self.signature = None;
        }
        if matches!(character, '(' | ',' | ')') { self.ask_for_signature() } else { None }
    }

    /// Requests the signature of the call at the cursor, unless the window already has it.
    pub(super) fn ask_for_signature(&mut self) -> Option<Effect> {
        let argument = self.argument_here().filter(|_| self.lacks_signature())?;
        if self.asked_signature.as_ref() == Some(&argument) {
            return None;
        }
        let position = self.document().selections().primary().range().start;
        let call = Call::Signature { file: argument.file, position };
        self.asked_signature = Some(argument.clone());
        Some(self.send(call, Waiting::Lookup(Lookup::Signature(argument))))
    }

    pub(super) fn receive_signature(
        &mut self,
        argument: Argument,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        self.asked_signature.take_if(|asked| *asked == argument);
        match result {
            Ok(Answer::Signature(signature))
                if self.argument_here().as_ref() == Some(&argument) =>
            {
                self.signature = Some((argument, signature));
                Vec::new()
            }
            // The user typed on. The host cancels a request when its file changes.
            Err(Problem::Outdated) => self.ask_for_signature().into_iter().collect(),
            _ => Vec::new(),
        }
    }

    /// Returns the signature of the call at the cursor, and the bytes of its current parameter.
    /// After a comma, the range is empty until the host has sent the next parameter.
    fn signature_here(&self) -> Option<(String, Range<usize>)> {
        let (argument, signature) = self.signature.as_ref()?;
        let Signature { label, parameter } = signature.as_ref()?;
        let here = self.argument_here()?;
        let is_same = here.place.start == argument.place.start
            && (here.file, &here.name) == (argument.file, &argument.name);
        let byte = |count| label.char_indices().nth(count).map_or(label.len(), |(byte, _)| byte);
        let range =
            if here == *argument { byte(parameter.start)..byte(parameter.end) } else { 0..0 };
        is_same.then(|| (label.clone(), range))
    }

    /// Returns the content of the minibuffer without a prompt or a message, and the bytes of its
    /// emphasized part. While the user types an argument, the signature comes before a diagnostic,
    /// because an incomplete call usually has one.
    pub(super) fn idle_line(&self) -> (String, Range<usize>) {
        let signature = self.signature_here();
        let is_typing =
            self.places.is_some() || self.here().is_some_and(|here| self.edited == Some(here));
        if is_typing && let Some(signature) = signature {
            return signature;
        }
        if let Some(fault) = self.fault_here() {
            return (fault, 0..0);
        }
        let title = self.title_here().filter(|title| !title.is_empty());
        let file = self.file();
        let is_on_name = file.name_at(file.cursor()).is_some_and(|name| file.cursor() < name.end);
        match (title, signature) {
            (Some(title), signature) if is_on_name || signature.is_none() => {
                (title.to_owned(), 0..0)
            }
            (_, signature) => signature.unwrap_or_default(),
        }
    }
}
