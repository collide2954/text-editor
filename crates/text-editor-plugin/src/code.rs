use serde::{Deserialize, Serialize};

use crate::manifest::{is_id, is_plain};

const LONGEST_HELP: usize = 100;
/// Maximum number of commands. The user reads them in one list with the commands of the editor.
const MOST_COMMANDS: usize = 64;
const MOST_KEYS: usize = 4;

/// The kind of view for the commands of the list above the minibuffer, which shows the keys that can
/// follow an incomplete key sequence. A plugin with such a command gets these keys.
pub const GUIDE: &str = "guide";

/// The code of a plugin, which is a WebAssembly component. It can use nothing of the system except
/// what the user has allowed.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeFile {
    pub wasm: String,
    /// Whether the plugin continues after the last window has closed, for a connection that has to
    /// last.
    #[serde(default)]
    pub stays: bool,
    #[serde(default)]
    pub rights: Vec<Right>,
    /// The programs that the code can run in a trusted project, after the user has allowed each one by
    /// its name. A program can start others and do what they can.
    #[serde(default)]
    pub programs: Vec<String>,
}

/// Something outside the plugin that its code can use after the user has allowed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Right {
    /// Connections to other computers.
    Network,
    /// Connections to programs on this computer, such as an SSH tunnel.
    Local,
    /// Its own secrets in the keyring of the system.
    Keyring,
    /// New files in the downloads folder.
    Downloads,
    /// The speakers and the microphone.
    Sound,
    /// Connections that other computers open, and with [`Right::Network`] also messages without a
    /// connection.
    Incoming,
}

impl Right {
    pub const ALL: [Self; 6] =
        [Self::Network, Self::Local, Self::Keyring, Self::Downloads, Self::Sound, Self::Incoming];

    /// Returns the name in the manifest and in the file with the answers of the user.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Local => "local",
            Self::Keyring => "keyring",
            Self::Downloads => "downloads",
            Self::Sound => "sound",
            Self::Incoming => "incoming",
        }
    }

    /// Returns the explanation for the question to the user.
    pub const fn help(self) -> &'static str {
        match self {
            Self::Network => "Connections to other computers",
            Self::Local => "Connections to programs on this computer, such as an SSH tunnel",
            Self::Keyring => "Its own secrets in the keyring of the system",
            Self::Downloads => "New files in the downloads folder",
            Self::Sound => "The speakers and the microphone",
            Self::Incoming => "Connections from other computers",
        }
    }
}

/// A command that the code of a plugin adds to the editor.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeCommand {
    /// The ID of the plugin, or a name that starts with it and a hyphen. No plugin can replace a
    /// command of the editor or of another plugin.
    pub name: String,
    pub help: String,
    /// The kinds of views that have the command. Without one, it is available everywhere. The kind
    /// [`GUIDE`] is not a view.
    #[serde(default)]
    pub views: Vec<String>,
    /// The keys in these views, such as `C-c C-a`.
    #[serde(default)]
    pub keys: Vec<String>,
    /// Whether the command works in the project of the current file. The user must trust it first.
    #[serde(default)]
    pub project: bool,
}

/// Returns an error message if the code of a manifest is not valid.
pub fn check(id: &str, code: Option<&CodeFile>, commands: &[CodeCommand]) -> Result<(), String> {
    if code.is_none() && !commands.is_empty() {
        return Err("its commands need code".into());
    }
    if code.is_some_and(|code| has_twice(&code.rights)) {
        return Err("it names a right twice".into());
    }
    if code.is_some_and(|code| has_twice(&code.programs)) {
        return Err("it names a program twice".into());
    }
    if commands.len() > MOST_COMMANDS {
        return Err(format!("it has more than {MOST_COMMANDS} commands"));
    }
    for (place, command) in commands.iter().enumerate() {
        let CodeCommand { name, help, views, keys, project } = command;
        let rest = name.strip_prefix(id);
        if !is_id(name) || !rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('-')) {
            return Err(format!("the command {name:?} must be {id}, or start with {id}-"));
        }
        if commands[..place].iter().any(|other| other.name == *name) {
            return Err(format!("it has the command {name} twice"));
        }
        if !is_plain(help) || help.len() > LONGEST_HELP {
            return Err(format!("the help of {name} is empty, too long or has special characters"));
        }
        if !views.iter().all(|view| is_id(view)) {
            return Err(format!("the command {name} has a view with an invalid name"));
        }
        if !keys.is_empty() && views.is_empty() {
            return Err(format!("the keys of {name} need a view"));
        }
        if *project && !views.is_empty() {
            return Err(format!("{name} is a command for a project, so it cannot have a view"));
        }
        if keys.len() > MOST_KEYS || !keys.iter().all(|keys| is_plain(keys)) {
            return Err(format!("the command {name} has invalid keys"));
        }
    }
    Ok(())
}

fn has_twice<T: PartialEq>(list: &[T]) -> bool {
    list.iter().enumerate().any(|(place, own)| list[..place].contains(own))
}

#[cfg(test)]
mod tests {
    use crate::{Manifest, Right};

    const START: &str = "id = 'chat'\nname = 'Chat'\nversion = '1.0.0'\ninterface = '1'\n";
    const CODE: &str = "[code]\nwasm = 'chat.wasm'\n";

    fn read(rest: &str) -> Result<Manifest, String> {
        Manifest::read(&format!("{START}{rest}"))
    }

    fn with_command(command: &str) -> Result<Manifest, String> {
        read(&format!("{CODE}[[command]]\nhelp = 'Open the chats'\n{command}"))
    }

    #[test]
    fn code_has_rights_and_commands() {
        let command = "name = 'chat-reply'\nviews = ['room']\nkeys = ['C-c C-r', 'r']\n";
        let manifest = with_command(command).unwrap();
        assert_eq!(manifest.commands[0].keys, ["C-c C-r", "r"]);
        let code = manifest.code.unwrap();
        assert_eq!((code.wasm.as_str(), code.stays, code.rights.len()), ("chat.wasm", false, 0));
        let code = read(&format!("{CODE}stays = true\nrights = ['network', 'sound']")).unwrap();
        let code = code.code.unwrap();
        assert_eq!((code.stays, code.rights), (true, vec![Right::Network, Right::Sound]));
    }

    #[test]
    fn each_right_has_one_name() {
        for right in Right::ALL {
            let code = read(&format!("{CODE}rights = ['{}']", right.name())).unwrap().code;
            assert_eq!(code.unwrap().rights, [right]);
        }
        assert!(read(&format!("{CODE}rights = ['files']")).unwrap_err().contains("files"));
        let error = read(&format!("{CODE}rights = ['sound', 'network', 'sound']")).unwrap_err();
        assert_eq!(error, "it names a right twice");
    }

    #[test]
    fn code_names_its_programs_without_a_path() {
        let programs = |list: &str| read(&format!("{CODE}programs = [{list}]"));
        let code = programs("'pixi', 'clang-format'").unwrap().code.unwrap();
        assert_eq!(code.programs, ["pixi", "clang-format"]);
        assert_eq!(read(CODE).unwrap().code.unwrap().programs.len(), 0);
        assert_eq!(programs("'a', 'b', 'a'").unwrap_err(), "it names a program twice");
        for name in ["", "/bin/sh", "../tool", "C:tool", "tool\\\\x", "\u{202e}"] {
            assert!(programs(&format!("\"{name}\"")).is_err(), "{name}");
        }
    }

    #[test]
    fn a_command_for_a_project_has_no_view() {
        assert!(with_command("name = 'chat'\nproject = true").unwrap().commands[0].project);
        assert!(!with_command("name = 'chat'").unwrap().commands[0].project);
        let error = with_command("name = 'chat'\nproject = true\nviews = ['room']").unwrap_err();
        assert_eq!(error, "chat is a command for a project, so it cannot have a view");
    }

    #[test]
    fn a_command_has_the_name_of_its_plugin() {
        for name in ["chat", "chat-reply"] {
            assert!(with_command(&format!("name = '{name}'")).is_ok(), "{name}");
        }
        for name in ["", "quit", "chatter", "chat-", "chat reply", "my-chat"] {
            let error = with_command(&format!("name = '{name}'")).unwrap_err();
            assert_eq!(error, format!("the command {name:?} must be chat, or start with chat-"));
        }
        let twice = "name = 'chat'\n[[command]]\nname = 'chat'\nhelp = 'Again'";
        assert_eq!(with_command(twice).unwrap_err(), "it has the command chat twice");
    }

    #[test]
    fn a_command_needs_code_and_its_keys_need_a_view() {
        let command = "[[command]]\nname = 'chat'\nhelp = 'Open the chats'\n";
        assert_eq!(read(command).unwrap_err(), "its commands need code");
        let error = with_command("name = 'chat'\nkeys = ['q']").unwrap_err();
        assert_eq!(error, "the keys of chat need a view");
        let error = with_command("name = 'chat'\nviews = ['a b']").unwrap_err();
        assert_eq!(error, "the command chat has a view with an invalid name");
        for keys in ["''", "'\u{202e}'", "'a', 'b', 'c', 'd', 'e'"] {
            let command = format!("name = 'chat'\nviews = ['room']\nkeys = [{keys}]");
            assert_eq!(with_command(&command).unwrap_err(), "the command chat has invalid keys");
        }
        let help = with_command("name = 'chat'").unwrap().commands[0].help.clone();
        let long = format!("{START}{CODE}[[command]]\nname = 'chat'\nhelp = '{}'", help.repeat(8));
        assert!(Manifest::read(&long).unwrap_err().starts_with("the help of chat is empty"));
    }
}
