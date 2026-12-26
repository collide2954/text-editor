//! The library that the user has selected. The folder of the plugin keeps it for the next session.

use std::rc::Rc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use text_editor_interface::{Answer, Call, Choice, Form, Outcome, path};

use super::Desk;
use crate::collection::Collection;
use crate::key::Used;
use crate::library::{Format, Found, find, is_current, read};

/// The file with the folder and the name of the library.
const LIBRARY: &str = "library.json";
/// The file with the keys in the documents.
const KEYS: &str = "keys.json";
/// The maximum number of keys to store.
const MOST_KEYS: usize = 10_000;
const FOLDER: &str = "Folder with the EndNote library: ";

/// The data that the plugin stores.
#[derive(Clone, Debug, Default)]
pub struct Setup {
    pub library: Option<Selected>,
    pub used: Vec<Used>,
}

/// The library that the user has selected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selected {
    pub folder: String,
    pub name: String,
}

impl Desk {
    /// Returns what the plugin has stored. A damaged file is like a missing one.
    pub async fn setup(&self) -> Result<Setup, String> {
        if let Some(setup) = &*self.setup.borrow() {
            return Ok(setup.clone());
        }
        let library = self.load(LIBRARY).await?;
        let used = self.load(KEYS).await?.unwrap_or_default();
        let setup = Setup { library, used };
        *self.setup.borrow_mut() = Some(setup.clone());
        Ok(setup)
    }

    async fn load<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, String> {
        match self.calls.call(Call::Load { name: name.into() }).await? {
            Outcome::Loaded(Some(content)) => Ok(serde_json::from_slice(&content).ok()),
            _ => Ok(None),
        }
    }

    async fn store(&self, name: &str, value: &impl Serialize) -> Result<(), String> {
        let content = serde_json::to_vec(value).map_err(|error| error.to_string())?;
        self.calls.call(Call::Save { name: name.into(), content }).await.map(drop)
    }

    /// Stores a key that a document has now, so that the reference keeps it.
    pub async fn keep_key(&self, own: Used) -> Result<(), String> {
        let mut setup = self.setup().await?;
        if setup.used.contains(&own) {
            return Ok(());
        }
        setup.used.push(own);
        let old = setup.used.len().saturating_sub(MOST_KEYS);
        setup.used.drain(..old);
        *self.setup.borrow_mut() = Some(setup.clone());
        self.store(KEYS, &setup.used).await
    }

    /// Whether the user has selected a library, now or before.
    pub async fn has_library(&self) -> Result<bool, String> {
        Ok(self.setup().await?.library.is_some() || self.select_library().await?)
    }

    /// Lets the user select a library. Returns false if the user cancels it.
    pub async fn select_library(&self) -> Result<bool, String> {
        let answer = self.questions.ask(FOLDER.into(), Form::Folder).await;
        let Some(Answer::Folder(folder)) = answer else { return Ok(false) };
        let found = find(self, &folder).await?;
        let name = if let [only] = &*found {
            only.name.clone()
        } else {
            let choices = found.iter().map(|own| Choice {
                name: own.name.clone(),
                detail: describe(own.format).into(),
                help: path::name(&own.file).to_owned(),
            });
            let form = Form::Choice { choices: choices.collect() };
            match self.questions.ask("EndNote library: ".into(), form).await {
                Some(Answer::Text(name)) => name,
                _ => return Ok(false),
            }
        };
        let library = Selected { folder, name };
        self.store(LIBRARY, &library).await?;
        let mut setup = self.setup().await?;
        setup.library = Some(library);
        *self.setup.borrow_mut() = Some(setup);
        *self.collection.borrow_mut() = None;
        Ok(true)
    }

    /// Returns the selected library. It reads the files again only if EndNote has changed them. If the
    /// folder is gone or not allowed any more, the user selects another one.
    pub async fn library(&self) -> Result<Option<Rc<Collection>>, String> {
        if !self.has_library().await? {
            return Ok(None);
        }
        let mut found = self.selected().await;
        if let Err(reason) = &found {
            self.say(reason.clone());
            if !self.select_library().await? {
                return Ok(None);
            }
            found = self.selected().await;
        }
        let found = found?;
        if let Some(own) = self.collection()
            && !self.is_new.get()
            && is_current(self, &found, &own.library).await
        {
            return Ok(Some(own));
        }
        let library = read(self, &found).await?;
        let own = Rc::new(Collection::new(library, &self.setup().await?.used));
        self.is_new.set(false);
        *self.collection.borrow_mut() = Some(Rc::clone(&own));
        Ok(Some(own))
    }

    /// Returns the files of the selected library.
    async fn selected(&self) -> Result<Found, String> {
        let selected = self.setup().await?.library.ok_or("No library is selected")?;
        let mut found = find(self, &selected.folder).await?;
        let place = found.iter().position(|own| own.name == selected.name);
        let place = place.ok_or_else(|| {
            format!("{} is not in {} any more", selected.name, path::name(&selected.folder))
        })?;
        Ok(found.swap_remove(place))
    }
}

const fn describe(format: Format) -> &'static str {
    match format {
        Format::Database => "library",
        Format::Xml => "XML export",
        Format::Ris => "RIS export",
    }
}
