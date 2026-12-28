//! The preview of the file at the cursor of a listing, in the pane below the listing.

use text_editor_protocol::{Answer, Call, Problem};

use super::{Cover, Editor, Effect, Waiting, explain};
use crate::documentation::Documentation;
use crate::listing::Listing;
use crate::panes::Extent;
use crate::path;

#[derive(Debug, Default)]
pub struct Preview {
    /// Path of the requested file. Until the response arrives, `text` has the previous file.
    path: String,
    pub text: Documentation,
}

impl Editor {
    /// Opens or closes the preview.
    pub(super) fn turn_preview(&mut self) {
        if self.cover == Some(Cover::Preview) {
            self.close_documentation();
        } else {
            self.covers.preview = Some(Preview::default());
            self.cover = Some(Cover::Preview);
            self.file_mut().follows = true;
        }
    }

    /// Requests the file at the cursor if it differs from the previewed one. Closes the preview if
    /// the current buffer is not a listing.
    pub(super) fn follow_preview(&mut self) -> Option<Effect> {
        if self.cover != Some(Cover::Preview) {
            return None;
        }
        let file = self.file();
        if file.listing.is_none() {
            // A listing in another pane keeps its preview.
            if !self.files.iter().any(|file| file.listing.is_some() && file.is_visible()) {
                self.close_documentation();
            }
            return None;
        }
        let path = file.line_here()?.path.clone();
        let preview = self.covers.preview.as_mut().filter(|preview| preview.path != path)?;
        preview.path.clone_from(&path);
        Some(self.send(Call::Read { path: path.clone() }, Waiting::Preview { path }))
    }

    /// Clears the path, so that the preview reads the file again, which may have changed.
    pub(super) fn preview_again(&mut self) {
        if let Some(preview) = &mut self.covers.preview {
            preview.path.clear();
        }
    }

    /// Shows the file in the preview, and requests its highlights.
    pub(super) fn receive_preview(
        &mut self,
        path: &str,
        result: Result<Answer, Problem>,
    ) -> Vec<Effect> {
        let (text, is_code) = match result {
            Ok(Answer::Text(text)) => (text, true),
            Ok(Answer::Folder(folder)) => (Listing::new(folder).summary(), false),
            Ok(_) => return Vec::new(),
            Err(problem) => (explain(&problem), false),
        };
        let text = Documentation::preview(path::name(path), &text, is_code);
        let Extent { rows: height, cells: width, .. } = self.tool_extent();
        // If the content is the same, the pane keeps its scroll position.
        if let Some(preview) = &mut self.covers.preview
            && preview.path == path
            && !preview.text.is_same(&text)
        {
            preview.text = text;
            preview.text.fit(width, height);
            if self.in_pane && self.cover == Some(Cover::Preview) {
                self.search_again();
            }
            if is_code {
                return vec![self.ask_for_colors(Cover::Preview, path.into())];
            }
        }
        Vec::new()
    }
}
