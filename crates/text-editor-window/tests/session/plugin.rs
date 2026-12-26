//! A plugin with code whose messages the test writes itself.

use text_editor_interface::{FromPlugin, ToPlugin, decode, encode};
use text_editor_plugin::CodeCommand;
use text_editor_protocol::{Call, Event, PluginVersion};
use text_editor_window::{Code, Contents, PluginNews};

use super::Session;

/// A command for some kinds of views.
pub fn command(name: &str, views: &[&str], keys: &[&str]) -> CodeCommand {
    let own = |list: &[&str]| list.iter().map(|text| (*text).to_owned()).collect();
    let (name, help) = (name.into(), "Helps.".into());
    CodeCommand { name, help, views: own(views), files: false, keys: own(keys), project: false }
}

/// The version 1.0.0 of a plugin from the catalog.
pub fn version(id: &str) -> PluginVersion {
    PluginVersion { id: id.into(), version: "1.0.0".into(), sha256: [0; 32], file: None }
}

impl Session {
    /// Activates a plugin with code, which has not started yet.
    pub fn install(&mut self, code: Code) {
        let version = version(&code.id);
        let contents = Contents { code: vec![code], ..Contents::default() };
        let news = PluginNews::Active { plugins: vec![version], contents, message: String::new() };
        let effects = self.editor.hear_plugins(news);
        self.take(effects);
    }

    pub fn command(&mut self, name: &str) {
        self.press("M-x");
        self.write(name);
        self.press("RET");
    }

    pub fn hear(&mut self, event: Event) {
        let effects = self.editor.hear(event);
        self.take(effects);
    }

    /// Sends a message of a plugin to the editor.
    pub fn tell(&mut self, plugin: &str, message: &FromPlugin) {
        let message = encode(message).unwrap();
        self.hear(Event::FromPlugin { plugin: plugin.into(), message });
    }

    /// Returns the messages to a plugin since the last call.
    pub fn told(&mut self, plugin: &str) -> Vec<ToPlugin> {
        let calls = std::mem::take(&mut self.calls);
        let told = calls.into_iter().filter_map(|request| match request.call {
            Call::ToPlugin { plugin: own, message } => {
                assert_eq!(own, plugin);
                Some(decode(&message).unwrap())
            }
            _ => None,
        });
        told.collect()
    }
}
