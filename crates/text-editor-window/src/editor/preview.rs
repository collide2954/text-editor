//! A look at the file at the cursor of a listing, in the pane below it.

use text_editor_protocol::{Answer, Call, Problem};

use super::{Cover, Editor, Effect, Waiting, explain};
use crate::documentation::Documentation;
use crate::listing::Listing;
use crate::path;

#[derive(Debug, Default)]
pub struct Preview {
    /// The file that the user wants to see. The text of the one before stays until its text is there.
    path: String,
    pub text: Documentation,
}

impl Editor {
    /// Starts the preview, or ends it.
    pub(super) fn turn_preview(&mut self) {
        if self.cover == Some(Cover::Preview) {
            self.close_documentation();
        } else {
            self.preview = Some(Preview::default());
            self.cover = Some(Cover::Preview);
            self.file_mut().follows = true;
        }
    }

    /// Asks for the file at the cursor when it is another one. The preview goes with its listing.
    pub(super) fn follow_preview(&mut self) -> Option<Effect> {
        if self.cover != Some(Cover::Preview) {
            return None;
        }
        let file = self.file();
        if file.listing.is_none() {
            self.close_documentation();
            return None;
        }
        let path = file.line_here()?.path.clone();
        let preview = self.preview.as_mut().filter(|preview| preview.path != path)?;
        preview.path.clone_from(&path);
        Some(self.send(Call::Read { path: path.clone() }, Waiting::Preview { path }))
    }

    /// Lets the preview read its file again, which can have changed.
    pub(super) fn preview_again(&mut self) {
        if let Some(preview) = &mut self.preview {
            preview.path.clear();
        }
    }

    pub(super) fn receive_preview(&mut self, path: &str, result: Result<Answer, Problem>) {
        let text = match result {
            Ok(Answer::Text(text)) => text,
            Ok(Answer::Folder(folder)) => Listing::new(folder).summary(),
            Ok(_) => return,
            Err(problem) => explain(&problem),
        };
        let text = Documentation::preview(path::name(path), &text);
        // The same text keeps the place where the user reads.
        if let Some(preview) = &mut self.preview
            && preview.path == path
            && !preview.text.is_same(&text)
        {
            preview.text = text;
        }
    }
}
