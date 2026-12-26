//! `endnote-cite` adds a citation to a document, and the reference to its `.bib` file.

use std::rc::Rc;

use text_editor_interface::text::plain_name;
use text_editor_interface::{
    Call, Choice, DocumentId, DocumentPlace, Outcome, Project, TextEdit, path,
};
use tokio::select;
use tokio::sync::SetOnce;

use super::Desk;
use crate::bib::{Entry, addition, entries, entry};
use crate::citation::insertion;
use crate::collection::{Collection, Order, authors, line};
use crate::header::{SETTINGS, of_document, of_settings, resolve};
use crate::key::Used;
use crate::library::Field;
use crate::work::{Index, Work};

/// The maximum number of rows in the prompt.
const MOST_CHOICES: usize = 200;
/// The maximum number of folders between a document and its project.
const DEEPEST: usize = 32;

impl Desk {
    /// Cites a reference of the user at the cursor.
    pub async fn cite(&self, place: DocumentPlace, project: Option<Project>) -> Result<(), String> {
        let document = self.documents.borrow().get(place.document).cloned();
        let document = document.ok_or("The document is not open any more")?;
        if document.path.to_lowercase().ends_with(".bib") {
            return Err("A citation goes into a Quarto or Markdown file".into());
        }
        // The editor opens the file only until the next key, so this is before the prompt.
        let bib = self.open_bib(&document.path, &document.text, project.as_ref()).await;
        if !self.has_library().await? {
            return Ok(());
        }
        let Some((own, index)) = self.choose_reference().await? else { return Ok(()) };
        let used = self.add(place, document.changes, bib.as_ref().ok(), &own, index)?;
        if let Err(reason) = bib {
            self.say(reason);
        }
        // The new keys need the only reference to the library.
        drop(own);
        self.keep_key(used).await?;
        self.renew_keys().await
    }

    /// Adds a reference to the `.bib` file and then to the text. Returns its key. An entry of the same
    /// work in the file already has a key, which stays.
    fn add(
        &self,
        place: DocumentPlace,
        changes: u32,
        bib: Option<&DocumentId>,
        own: &Collection,
        index: usize,
    ) -> Result<Used, String> {
        let documents = self.documents.borrow();
        let document = documents.get(place.document).filter(|own| own.changes == changes);
        let document =
            document.ok_or("The text has changed, so EndNote did not cite the reference")?;
        let reference = &own.library.references[index];
        let mut key = own.keys[index].clone();
        if let Some(id) = bib
            && let Some(bib) = documents.get(*id)
        {
            let entries = entries(&bib.text);
            let works: Vec<_> = entries.iter().map(Entry::work).collect();
            if let Some(known) = Index::new(&works).find(&Work::of(reference)) {
                key.clone_from(&entries[known].key);
            } else {
                // Another work in the file can have this key.
                let is_taken =
                    |key: &String| entries.iter().any(|own| own.key.eq_ignore_ascii_case(key));
                let others = ('b'..='z').map(|letter| format!("{key}{letter}"));
                let free = [key.clone()].into_iter().chain(others).find(|key| !is_taken(key));
                key = free.ok_or("The .bib file has too many similar keys")?;
                let end = bib.text.chars().count();
                let end = u32::try_from(end).map_err(|_| "The .bib file is too large")?;
                let text = addition(&bib.text, &entry(reference, &key));
                self.tell(vec![bib.replace(*id, TextEdit { start: end, end, text })]);
            }
        }
        match insertion(&document.text, place.position, &key) {
            Some(edit) => self.tell(vec![document.replace(place.document, edit)]),
            None => self.say(format!("The citation has {key} already")),
        }
        Ok(Used::new(&key, reference))
    }

    /// Computes the keys of the library again after a new one is in use.
    async fn renew_keys(&self) -> Result<(), String> {
        let used = self.setup().await?.used;
        if let Some(own) = &mut *self.collection.borrow_mut()
            && let Some(own) = Rc::get_mut(own)
        {
            own.use_keys(&used);
        }
        self.draw();
        Ok(())
    }

    /// Lets the user search in the library, while the plugin is still reading it.
    async fn choose_reference(&self) -> Result<Option<(Rc<Collection>, usize)>, String> {
        let library = SetOnce::new();
        let find = async |text: String| {
            let own: &Result<Option<Rc<Collection>>, String> = library.wait().await;
            Ok(own.clone()?.map_or_default(|own| choices(&own, &text)))
        };
        let search = async {
            let key = self.questions.search("Cite: ".into(), find).await?;
            let own = library.get()?.clone().ok()??;
            let index = own.keys.iter().position(|own| *own == key)?;
            Some((own, index))
        };
        let load = async {
            let result = self.library().await;
            let reason = result.as_ref().err().cloned();
            let _ = library.set(result);
            match reason {
                Some(reason) => reason,
                None => std::future::pending().await,
            }
        };
        select! {
            biased;
            chosen = search => Ok(chosen),
            reason = load => Err(reason),
        }
    }

    /// Opens the `.bib` file of a document behind it. The error is a hint for the user.
    async fn open_bib(
        &self,
        document: &str,
        text: &str,
        project: Option<&Project>,
    ) -> Result<DocumentId, String> {
        let files = self.named_files(document, text, project).await;
        let is_bib = |file: &&String| file.to_lowercase().ends_with(".bib");
        let file = files.iter().find(is_bib).ok_or_else(|| match files.first() {
            Some(other) => format!(
                "The reference is not in {}, because it is not a .bib file",
                plain_name(path::name(other))
            ),
            None => "Add the line `bibliography: references.bib` to the header of the document, \
                     and cite the reference again"
                .to_owned(),
        })?;
        if let Some(id) = self.documents.borrow().at(file) {
            return Ok(id);
        }
        match self.calls.call(Call::OpenDocument { path: file.clone() }).await {
            Ok(Outcome::Document(id)) => Ok(id),
            Ok(_) => Err("The editor did not open the .bib file".into()),
            Err(reason) => {
                Err(format!("The reference is not in {}: {reason}", plain_name(path::name(file))))
            }
        }
    }

    /// Returns the paths of the bibliographies that a document names, or else those of its project.
    async fn named_files(
        &self,
        document: &str,
        text: &str,
        project: Option<&Project>,
    ) -> Vec<String> {
        let project = project.map(|project| project.folder.as_str());
        let mut folder = path::parent(document).unwrap_or_default();
        let named = of_document(text);
        if !named.is_empty() {
            return named.iter().map(|file| resolve(folder, project, file)).collect();
        }
        let Some(project) = project else { return Vec::new() };
        for _ in 0..DEEPEST {
            for name in SETTINGS {
                let call = Call::ReadFile { path: path::join(folder, name) };
                if let Ok(Outcome::Content(content)) = self.calls.call(call).await {
                    let named = of_settings(&String::from_utf8_lossy(&content));
                    if !named.is_empty() {
                        let paths = named.iter().map(|file| resolve(folder, Some(project), file));
                        return paths.collect();
                    }
                }
            }
            match path::parent(folder).filter(|_| folder != project) {
                Some(parent) => folder = parent,
                None => break,
            }
        }
        Vec::new()
    }
}

/// Returns the rows for the text in the prompt. The name of a row is its key, so the references of one
/// work have one row.
fn choices(own: &Collection, text: &str) -> Vec<Choice> {
    let mut choices: Vec<Choice> = Vec::new();
    for index in own.find(text, Order::Author) {
        let reference = &own.library.references[index];
        let name = own.keys[index].clone();
        if choices.len() == MOST_CHOICES {
            break;
        }
        if choices.iter().all(|choice| choice.name != name) {
            let detail = format!("{} {}", authors(reference), reference.year().unwrap_or_default());
            choices.push(Choice { name, detail, help: line(reference, Field::Title) });
        }
    }
    choices
}
