use std::collections::BTreeMap;

use text_editor_interface::{DocumentEvent, DocumentId, FromPlugin, TextEdit, edited};

/// The open files that the plugin follows.
#[derive(Debug, Default)]
pub struct Documents(BTreeMap<DocumentId, Document>);

/// An open file.
#[derive(Clone, Debug)]
pub struct Document {
    pub path: String,
    pub text: String,
    /// The number of changes since the file has opened.
    pub changes: u32,
}

impl Documents {
    pub fn receive(&mut self, event: DocumentEvent) {
        match event {
            DocumentEvent::Opened(own) => {
                let document = Document { path: own.path, text: own.text, changes: 0 };
                self.0.insert(own.id, document);
            }
            DocumentEvent::Changed { document, edits } => {
                if let Some(own) = self.0.get_mut(&document) {
                    own.text = edited(&own.text, &edits);
                    own.changes = own.changes.wrapping_add(1);
                }
            }
            DocumentEvent::Closed { document } => drop(self.0.remove(&document)),
            _ => {}
        }
    }

    pub fn get(&self, id: DocumentId) -> Option<&Document> {
        self.0.get(&id)
    }

    /// Returns the document with a path.
    pub fn at(&self, path: &str) -> Option<DocumentId> {
        self.0.iter().find(|(_, own)| own.path == path).map(|(id, _)| *id)
    }
}

impl Document {
    /// Returns the message that makes an edit in this document.
    pub fn replace(&self, id: DocumentId, edit: TextEdit) -> FromPlugin {
        let TextEdit { start, end, text } = edit;
        FromPlugin::Replace { document: id, changes: self.changes, start, end, text }
    }
}
