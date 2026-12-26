use text_editor_protocol::{Answer, Call, Problem};

use super::reading::Cover;
use super::{Editor, Effect, Here, Lookup, Waiting, explain};
use crate::documentation::Documentation;

impl Editor {
    /// Returns the position of the cursor, if the minibuffer can show the type of the name there or
    /// the signature of the call around it. The window calls [`Editor::describe`] after this value
    /// has not changed for a short time.
    pub fn resting(&self) -> Option<Here> {
        let is_quiet = self.prompt.is_none() && self.pending.is_empty() && self.message.is_empty();
        self.here().filter(|_| is_quiet && (self.can_show_title() || self.lacks_signature()))
    }

    /// Whether the cursor is on a name, and the minibuffer has room for its type.
    fn can_show_title(&self) -> bool {
        let file = self.file();
        let selections = file.document.selections();
        !self.in_pane
            && self.list.is_none()
            && selections.len() == 1
            && selections.primary().is_empty()
            && file.name_at(file.cursor()).is_some()
            && file.fault_here().is_none()
    }

    /// Requests the type of the name at the cursor and the signature of the call around it, unless
    /// the cursor has moved away from `here`.
    pub fn describe(&mut self, here: Here) -> Vec<Effect> {
        if self.resting() != Some(here) {
            return Vec::new();
        }
        let call = Call::Describe { file: here.file, position: here.position };
        let title =
            self.can_show_title().then(|| self.send(call, Waiting::Lookup(Lookup::Title(here))));
        title.into_iter().chain(self.ask_for_signature()).collect()
    }

    pub(super) fn receive_title(&mut self, here: Here, result: Result<Answer, Problem>) {
        if let Ok(Answer::Description { title, .. }) = result {
            self.title = Some((here, title.lines().next().unwrap_or_default().to_owned()));
        }
    }

    /// Returns the type of the name at the cursor, if the host has sent it.
    pub(super) fn title_here(&self) -> Option<&str> {
        let (here, title) = self.title.as_ref()?;
        (self.can_show_title() && self.here() == Some(*here)).then_some(title)
    }

    pub(super) fn ask_for_documentation(&mut self) -> Vec<Effect> {
        let Some(here) = self.here() else {
            self.message = "No file is open".into();
            return Vec::new();
        };
        let call = Call::Describe { file: here.file, position: here.position };
        vec![self.send(call, Waiting::Lookup(Lookup::Documentation(here)))]
    }

    /// Shows the documentation, and requests the highlights of its code.
    pub(super) fn receive_documentation(
        &mut self,
        here: Here,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        match result {
            _ if self.here() != Some(here) || self.prompt.is_some() => {}
            Ok(Answer::Description { title, text }) if !(title.is_empty() && text.is_empty()) => {
                self.covers.help = Some(Documentation::help(&title, &text));
                self.read_in(Cover::Help);
                let path = self.file().path().to_owned();
                return vec![self.ask_for_colors(Cover::Help, path)];
            }
            Ok(_) => self.message = "No documentation found".into(),
            Err(problem) => self.message = explain(&problem),
        }
        Vec::new()
    }

    /// Requests the highlights of the code in a document, in the language of the file at `path`.
    pub(super) fn ask_for_colors(&mut self, cover: Cover, path: String) -> Effect {
        let code = self.covers.get(cover).map_or_default(Documentation::code);
        let call = Call::Color { path, code: code.clone() };
        self.send(call, Waiting::Lookup(Lookup::Colors { cover, code }))
    }

    /// Stores the highlights, unless the document has other code by now.
    pub(super) fn receive_colors(
        &mut self,
        cover: Cover,
        code: &[String],
        result: Result<Answer, Problem>,
    ) {
        if let (Ok(Answer::Colors(colors)), Some(text)) = (result, self.covers.get_mut(cover))
            && text.code() == code
        {
            text.color(colors);
        }
    }
}
