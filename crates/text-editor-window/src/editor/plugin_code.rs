//! The commands, the views and the questions of plugins with code. The code runs on the host.

use std::collections::{BTreeMap, HashMap};

use jiff::tz::TimeZone;
use text_editor_interface::text::plain_name;
use text_editor_interface::{
    Answer, Call as PluginCall, Form, FromPlugin, Outcome, Place, Program, Project, QuestionId,
    RequestId, ToPlugin, View, ViewId, decode, encode,
};
use text_editor_plugin::{CodeCommand, GUIDE, Right};
use text_editor_protocol::{Answer as HostAnswer, Call, PluginVersion, Problem, Request};

use super::choices::Choices;
use super::prompts::{Prompt, Purpose};
use super::questions::Blocked;
use super::{CANCEL, Editor, Effect, UNANSWERED, Waiting, explain};
use crate::catalog;
use crate::file::File;
use crate::key::{Key, Name};
use crate::path;
use crate::picture::Picture;
use crate::plugin_view::{Pictures, PluginView};
use crate::plugins::Code;
use crate::terminal::{Input, rest};

/// The keys of the plugin commands in one kind of view.
pub(super) type Keys = HashMap<Vec<Key>, String>;

/// The code of a plugin that runs for this window.
#[derive(Debug, Default)]
struct Running {
    name: String,
    /// The messages for the plugin until the host has started its code, and `None` after that.
    waiting: Option<Vec<ToPlugin>>,
    pictures: Pictures,
    /// The number for the mode line.
    count: u32,
    /// The reason to ask before the window closes.
    unfinished: Option<String>,
}

/// The plugins with code.
#[derive(Debug)]
pub(super) struct PluginCode {
    /// The commands and the rights of the active plugins.
    active: Vec<Code>,
    /// The keys by the ID of the plugin and the kind of the view.
    keys: HashMap<(String, String), Keys>,
    running: BTreeMap<String, Running>,
    /// Whether the window has the keyboard focus.
    has_focus: bool,
    /// The last message about the visible lines, and its plugin.
    shown: Option<(String, ToPlugin)>,
    /// The plugin of the last command or answer, until the next key. Its questions open at once.
    expected: Option<String>,
    /// The view that a plugin has shown during a prompt. It is shown after the prompt closes.
    late: Option<(String, ViewId)>,
}

impl Default for PluginCode {
    fn default() -> Self {
        Self {
            active: Vec::new(),
            keys: HashMap::new(),
            running: BTreeMap::new(),
            has_focus: true,
            shown: None,
            expected: None,
            late: None,
        }
    }
}

impl PluginCode {
    /// Returns the plugin of a command, and the command.
    fn command(&self, name: &str) -> Option<(&Code, &CodeCommand)> {
        self.active.iter().find_map(|code| {
            let mut commands = code.commands.iter();
            Some((code, commands.find(|command| command.name == name)?))
        })
    }

    /// Returns the description of a command.
    pub fn help_of(&self, name: &str) -> Option<&str> {
        self.command(name).map(|(_, command)| command.help.as_str())
    }

    /// Returns the keys of a plugin in one kind of view.
    pub fn keys_of(&self, plugin: &str, view: &str) -> Option<&Keys> {
        self.keys.get(&(plugin.to_owned(), view.to_owned()))
    }

    /// Returns the plugins that list the keys after an incomplete key sequence.
    pub fn guides(&self) -> impl Iterator<Item = &str> {
        let is_guide = |command: &CodeCommand| command.views.iter().any(|view| view == GUIDE);
        let guides = self.active.iter().filter(move |code| code.commands.iter().any(is_guide));
        guides.map(|code| code.id.as_str())
    }

    pub fn is_running(&self, plugin: &str) -> bool {
        self.running.contains_key(plugin)
    }

    pub const fn has_focus(&self) -> bool {
        self.has_focus
    }

    /// Returns the commands of all active plugins.
    pub fn commands(&self) -> impl Iterator<Item = &CodeCommand> {
        self.active.iter().flat_map(|code| &code.commands)
    }

    /// Returns the name of the command that shows a plugin from anywhere.
    fn start_of(&self, plugin: &str) -> Option<&str> {
        let code = self.active.iter().find(|code| code.id == plugin)?;
        let mut general = code.commands.iter().filter(|command| command.views.is_empty());
        general.next().map(|command| command.name.as_str())
    }

    /// Returns the names of the running plugins with their numbers for the mode line.
    pub fn counts(&self) -> Vec<(String, u32)> {
        let running = self.running.values().filter(|running| running.count > 0);
        running.map(|running| (running.name.clone(), running.count)).collect()
    }

    /// Returns the first reason to ask before the window closes.
    pub fn unfinished(&self) -> Option<String> {
        self.running.values().find_map(|running| running.unfinished.clone())
    }

    /// Records a key of the user, after which a plugin does not take the keyboard focus any more.
    pub fn note_key(&mut self) {
        self.expected = None;
    }
}

/// Whether the window needs a key itself, so that no plugin can bind it.
fn is_reserved(key: Key) -> bool {
    let is_prefix = |character, is_bound: bool| key.name == Name::Character(character) && is_bound;
    key == CANCEL
        || key.name == Name::Escape
        || is_prefix('x', key.control)
        || is_prefix('x', key.alt)
}

fn read_keys(keys: &str) -> Option<Vec<Key>> {
    let keys: Vec<Key> = keys.split(' ').map(str::parse).collect::<Result<_, _>>().ok()?;
    keys.first().is_some_and(|key| !is_reserved(*key)).then_some(keys)
}

/// Returns the effect that sends a call without a reply to the host.
const fn to_host(call: Call) -> Effect {
    Effect::Send(Request { id: UNANSWERED, call })
}

impl Editor {
    /// Records whether the window has the keyboard focus. Without it, a plugin treats nothing as
    /// read, and the list of the next keys closes.
    pub fn set_focus(&mut self, has_focus: bool) {
        self.code.has_focus = has_focus;
        if !has_focus {
            self.guides.close();
        }
    }

    /// Replaces the commands of the active plugins. A command such as `chat-room` can belong to the
    /// plugin `chat` and to the plugin `chat-room`. It then belongs to the one with the longer ID.
    pub(super) fn receive_commands(&mut self, mut active: Vec<Code>) {
        let ids: Vec<_> =
            active.iter().map(|code| (code.id.len(), code.commands.clone())).collect();
        for code in &mut active {
            let others = || ids.iter().filter(|(length, _)| *length > code.id.len());
            let is_taken = |name: &str| {
                others().any(|(_, commands)| commands.iter().any(|command| command.name == name))
            };
            code.commands.retain(|command| !is_taken(&command.name));
        }
        self.guides.renew();
        self.code.keys.clear();
        for code in &active {
            for CodeCommand { name, views, keys, .. } in &code.commands {
                let keys: Vec<_> = keys.iter().filter_map(|keys| read_keys(keys)).collect();
                for view in views {
                    let own = self.code.keys.entry((code.id.clone(), view.clone())).or_default();
                    own.extend(keys.iter().map(|keys| (keys.clone(), name.clone())));
                }
            }
        }
        self.code.active = active;
    }

    /// Stops the code of the plugins that were removed or replaced since `before`. The next command
    /// starts the new code.
    pub(super) fn stop_replaced(&mut self, before: &[PluginVersion]) -> Vec<Effect> {
        let package = |list: &[PluginVersion], id: &str| {
            list.iter().find(|plugin| plugin.id == id).map(|plugin| plugin.sha256)
        };
        let active = self.plugins.as_deref().unwrap_or_default();
        let is_replaced = |id: &&String| package(before, id) != package(active, id);
        let replaced: Vec<_> = self.code.running.keys().filter(is_replaced).cloned().collect();
        let stop = |plugin: String| {
            self.lose_plugin(&plugin, "");
            to_host(Call::StopPlugin { plugin })
        };
        replaced.into_iter().map(stop).collect()
    }

    /// Returns the keys of the plugin that has the current view.
    pub(super) fn plugin_keys(&self) -> Option<&Keys> {
        let view = self.file().plugin_view.as_deref().filter(|_| !self.in_pane)?;
        self.code.keys_of(&view.plugin, &view.kind)
    }

    /// Whether the cursor is in a view of a plugin without an input.
    pub(super) fn in_plugin_list(&self) -> bool {
        let view = self.file().plugin_view.as_deref();
        !self.in_pane && view.is_some_and(|view| !view.has_input())
    }

    pub(super) fn pictures(&self) -> Option<&Pictures> {
        let view = self.file().plugin_view.as_deref()?;
        self.code.running.get(&view.plugin).map(|running| &running.pictures)
    }

    pub(super) fn name_of_plugin(&self, id: &str) -> String {
        let code = self.code.active.iter().find(|code| code.id == id);
        let manifest = self.plugin_list.manifest(id);
        let name = code.map(|code| &code.name).or_else(|| Some(&manifest?.name));
        name.map_or_else(|| catalog::name(id), String::as_str).to_owned()
    }

    /// Runs a command of a plugin, which starts the code of the plugin if it is not running.
    pub(super) fn run_plugin_command(&mut self, name: &str) -> Vec<Effect> {
        self.end_search();
        self.close_list();
        let Some((code, command)) = self.code.command(name) else {
            self.message = format!("No active plugin has the command {name}");
            return Vec::new();
        };
        let (plugin, plugin_name) = (code.id.clone(), code.name.clone());
        let view = self.file().plugin_view.as_deref().filter(|_| !self.in_pane);
        let own = view.filter(|view| view.plugin == plugin);
        if !command.views.is_empty() {
            let is_here = own.is_some_and(|view| command.views.contains(&view.kind));
            if !is_here {
                self.message = format!("This command does not work here, only in {plugin_name}");
                return Vec::new();
            }
            if own.is_some_and(|view| view.has_ended) {
                let start = self.code.start_of(&plugin);
                let start = start.map_or_default(|start| format!(". M-x {start} starts it"));
                self.message = format!("{plugin_name} is not running{start}");
                return Vec::new();
            }
        }
        if let Some(reason) = &self.ended {
            self.message.clone_from(reason);
            return Vec::new();
        }
        let place = own.filter(|view| !view.has_ended).map(|view| self.place_in(view));
        if command.project && place.is_none() {
            return self.ask_for_project(plugin, name);
        }
        let command = name.to_owned();
        self.send_command(&plugin, name, ToPlugin::Run { command, place })
    }

    /// Requests the project of the current file or folder for a command.
    fn ask_for_project(&mut self, plugin: String, command: &str) -> Vec<Effect> {
        let path = self.file().path().to_owned();
        if path.is_empty() {
            self.message = "This command needs a file or folder".into();
            return Vec::new();
        }
        if !self.is_saved_for(Blocked::PluginCommand(command.to_owned())) {
            return Vec::new();
        }
        let waiting = Waiting::ProjectFor { plugin: plugin.clone(), command: command.to_owned() };
        vec![self.send(Call::ProjectFor { plugin, path }, waiting)]
    }

    /// Runs a command of a plugin in a project.
    pub(super) fn receive_project(
        &mut self,
        plugin: &str,
        command: String,
        result: Result<HostAnswer, Problem>,
    ) -> Vec<Effect> {
        match result {
            Ok(HostAnswer::Project { folder, path, environment }) => {
                let project = Project { folder, path, environment };
                let name = command.clone();
                self.send_command(plugin, &name, ToPlugin::RunIn { command, project })
            }
            Ok(_) => Vec::new(),
            Err(problem) => {
                self.receive_refusal(problem, Blocked::PluginCommand(command));
                Vec::new()
            }
        }
    }

    /// Sends a command to a plugin, and starts the plugin first if it is not running.
    fn send_command(&mut self, plugin: &str, name: &str, message: ToPlugin) -> Vec<Effect> {
        let mut effects = Vec::new();
        if !self.code.running.contains_key(plugin) {
            effects.push(self.start_plugin(plugin, Some(name)));
        }
        self.code.expected = Some(plugin.to_owned());
        effects.extend(self.tell_plugin(plugin, message));
        effects
    }

    /// Returns the place of the cursor in the current view.
    fn place_in(&self, view: &PluginView) -> Place {
        let number = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
        let file = self.file();
        let line = file.document.text().place(file.cursor()).line;
        Place {
            view: view.id,
            line: number(line),
            item: view.item(line),
            input: view.has_input().then(|| file.input()),
            cursor: file.cursor_in_input().map(number),
        }
    }

    pub(super) fn start_plugin(&mut self, plugin: &str, command: Option<&str>) -> Effect {
        let name = self.name_of_plugin(plugin);
        let running = Running { name, waiting: Some(Vec::new()), ..Running::default() };
        self.code.running.insert(plugin.to_owned(), running);
        let call = Call::StartPlugin {
            plugin: plugin.to_owned(),
            zone: TimeZone::system().iana_name().unwrap_or("UTC").to_owned(),
            width: u16::try_from(self.size.1).unwrap_or(u16::MAX),
        };
        let (plugin, command) = (plugin.to_owned(), command.map(str::to_owned));
        self.send(call, Waiting::StartPlugin { plugin, command })
    }

    pub(super) fn receive_start(
        &mut self,
        plugin: &str,
        command: Option<String>,
        result: Result<HostAnswer, Problem>,
    ) -> Vec<Effect> {
        match result {
            Ok(_) => {
                let running = self.code.running.get_mut(plugin);
                let waiting = running.and_then(|running| running.waiting.take());
                let waiting = waiting.unwrap_or_default().into_iter();
                waiting.filter_map(|message| self.tell_plugin(plugin, message)).collect()
            }
            Err(problem) => {
                self.code.running.remove(plugin);
                let is_guide = self.code.guides().any(|guide| guide == plugin);
                match command {
                    Some(command) => {
                        self.receive_refusal(problem, Blocked::PluginCommand(command));
                    }
                    // The host has not received the package yet, so the next key sequence tries again.
                    None if is_guide && problem == Problem::UnknownPlugin => {}
                    None => {
                        if is_guide {
                            self.guides.stop(plugin);
                        }
                        self.message = explain(&problem);
                    }
                }
                Vec::new()
            }
        }
    }

    /// Connects to a plugin that has continued without a window, or stops it if it was removed in
    /// the meantime.
    pub(super) fn find_plugin(&mut self, plugin: &str) -> Vec<Effect> {
        if self.code.running.contains_key(plugin) {
            return Vec::new();
        }
        if self.plugins.as_ref().is_some_and(|active| active.iter().all(|own| own.id != plugin)) {
            return vec![to_host(Call::StopPlugin { plugin: plugin.to_owned() })];
        }
        vec![self.start_plugin(plugin, None)]
    }

    /// Sends a message to a plugin, or keeps it until the plugin has started.
    pub(super) fn tell_plugin(&mut self, plugin: &str, message: ToPlugin) -> Option<Effect> {
        let running = self.code.running.get_mut(plugin)?;
        if let Some(waiting) = &mut running.waiting {
            waiting.push(message);
            return None;
        }
        let message = encode(&message).ok()?;
        Some(to_host(Call::ToPlugin { plugin: plugin.to_owned(), message }))
    }

    /// Reports a new width of the window to all plugins.
    pub(super) fn tell_width(&mut self) -> Vec<Effect> {
        let width = u16::try_from(self.size.1).unwrap_or(u16::MAX);
        let plugins: Vec<_> = self.code.running.keys().cloned().collect();
        let tell = |plugin: String| self.tell_plugin(&plugin, ToPlugin::Resized { width });
        plugins.into_iter().filter_map(tell).collect()
    }

    pub(super) fn view(&self, plugin: &str, id: ViewId) -> Option<usize> {
        self.files.iter().position(|file| {
            let view = file.plugin_view.as_deref();
            view.is_some_and(|view| view.plugin == plugin && view.id == id && !view.has_ended)
        })
    }

    /// Handles a message of a plugin.
    pub(super) fn hear_plugin(&mut self, plugin: &str, message: &[u8]) -> Vec<Effect> {
        let Some(running) = self.code.running.get_mut(plugin) else { return Vec::new() };
        let Ok(message) = decode(message) else { return self.end_wrong_plugin(plugin) };
        match message {
            FromPlugin::Open(view) => self.open_view(plugin, view),
            FromPlugin::Change { view, first, end, lines } => {
                let Some(index) = self.view(plugin, view) else { return Vec::new() };
                let place = |line: u32| usize::try_from(line).unwrap_or(usize::MAX);
                let mut is_valid = false;
                self.files[index].change_view(|view| {
                    is_valid = view.change(place(first)..place(end), lines);
                });
                if !is_valid {
                    return self.end_wrong_plugin(plugin);
                }
            }
            FromPlugin::Status { view, status, is_unfinished } => {
                if let Some(index) = self.view(plugin, view)
                    && let Some(view) = &mut self.files[index].plugin_view
                {
                    (view.status, view.is_unfinished) = (plain_name(&status), is_unfinished);
                }
            }
            FromPlugin::Edit { view, old, new, cursor } => {
                if let Some(index) = self.view(plugin, view) {
                    let cursor = cursor.and_then(|cursor| usize::try_from(cursor).ok());
                    self.files[index].edit_input(&old, &new, cursor);
                }
            }
            FromPlugin::Show { view } => {
                self.code.late = Some((plugin.to_owned(), view));
                if self.pending.is_empty() {
                    self.show_late_view();
                }
            }
            FromPlugin::Go { view, line, cell } => {
                let rows = if self.has_pane() { rest(self.size.0) } else { self.size.0 };
                if let Some(index) = self.view(plugin, view) {
                    let line = usize::try_from(line).unwrap_or(usize::MAX);
                    self.files[index].go_to_cell(line, cell.into(), rows);
                }
            }
            FromPlugin::Point { view, line, cell } => {
                if let Some(index) = self.view(plugin, view) {
                    let line = usize::try_from(line).unwrap_or(usize::MAX);
                    self.files[index].point_to_cell(line, cell.into());
                }
            }
            FromPlugin::Close { view } => {
                let index = self.view(plugin, view);
                if let Some(index) = index.filter(|index| !self.files[*index].has_text_of_user()) {
                    return self.close_view(index);
                }
            }
            FromPlugin::Say(text) => self.message = plain_name(&text),
            FromPlugin::Ask { question, label, form } => {
                return self.ask_for_plugin(plugin, question, &label, form);
            }
            FromPlugin::Found { question, text, choices, problem } => {
                return self.receive_choices(plugin, question, &text, choices, &problem);
            }
            FromPlugin::Withdraw { question } => self.withdraw(plugin, Some(question)),
            FromPlugin::Count(count) => running.count = count,
            FromPlugin::Browse(page) => return self.browse_for_plugin(plugin, page),
            FromPlugin::Picture { picture, width, height, pixels } => {
                match Picture::new(width, height, pixels) {
                    Some(pixels) => drop(running.pictures.insert(picture, pixels)),
                    None => return self.end_wrong_plugin(plugin),
                }
            }
            FromPlugin::Forget { picture } => drop(running.pictures.remove(&picture)),
            FromPlugin::Unfinished(reason) => {
                running.unfinished = reason.map(|reason| plain_name(&reason));
            }
            FromPlugin::Call { request, call: PluginCall::RunInTerminal(program) } => {
                return self.run_for_plugin(plugin, request, program);
            }
            // The host answers the other calls.
            FromPlugin::Call { .. } => {}
            FromPlugin::Guide(guide) => self.show_guide(plugin, guide),
        }
        Vec::new()
    }

    /// Stops a plugin that has sent a message without a meaning.
    pub(super) fn end_wrong_plugin(&mut self, plugin: &str) -> Vec<Effect> {
        let name = self.name_of_plugin(plugin);
        self.lose_plugin(plugin, &format!("{name} has stopped, because it sent a wrong message"));
        vec![to_host(Call::StopPlugin { plugin: plugin.to_owned() })]
    }

    /// Adds a view. It takes the place of the one with the same ID, or of the view with the same name
    /// that is left from an earlier run of the plugin.
    fn open_view(&mut self, plugin: &str, content: View) {
        let id = content.id;
        let (view, input) = PluginView::new(plugin, &self.name_of_plugin(plugin), content);
        let is_left = |file: &File| {
            file.plugin_view.as_deref().is_some_and(|old| {
                old.has_ended
                    && (&old.plugin, &old.kind, &old.name) == (&view.plugin, &view.kind, &view.name)
            })
        };
        let old = self.view(plugin, id).or_else(|| self.files.iter().position(is_left));
        // The plugin counts its changes from here.
        self.code.shown.take_if(|(own, message)| {
            own == plugin && matches!(message, ToPlugin::Shown { view, .. } if *view == id)
        });
        match old {
            Some(index) => self.files[index].renew(view, &input),
            None => self.files.push(File::of_view(view, &input, self.size.1)),
        }
    }

    /// Shows the view that a plugin has shown during a prompt, after the prompt has closed. A view
    /// does not appear while the user works elsewhere, because it would get the keys for a file.
    pub(super) fn show_late_view(&mut self) {
        if self.prompt.is_none()
            && let Some((plugin, view)) = self.code.late.take()
            && let Some(index) = self.view(&plugin, view)
        {
            if !self.is_expected(&plugin) {
                if index != self.current {
                    self.message = format!("{} is open. C-x b shows it", self.files[index].name());
                }
                return;
            }
            self.in_pane = false;
            self.show(index);
            self.file_mut().follows = true;
        }
    }

    fn close_view(&mut self, index: usize) -> Vec<Effect> {
        // The question about the changes in this view would now be about the next file.
        if index == self.current {
            self.prompt.take_if(|prompt| prompt.purpose == Purpose::CloseChanged { file: None });
        }
        let effect = self.tell_closed(index);
        self.remove(index);
        effect.into_iter().collect()
    }

    /// Reports to its plugin that a view closes.
    pub(super) fn tell_closed(&mut self, index: usize) -> Option<Effect> {
        let view = self.files[index].plugin_view.as_deref().filter(|view| !view.has_ended)?;
        let (plugin, view) = (view.plugin.clone(), view.id);
        self.tell_plugin(&plugin, ToPlugin::Closed { view })
    }

    /// Returns to the last file.
    pub(super) fn quit_view(&mut self) {
        if self.file().plugin_view.is_none() || self.in_pane {
            self.message = "This command works only in a view of a plugin".into();
        } else if let Some(&index) = self.others("").first() {
            self.show(index);
        } else {
            self.message = "No other file is open".into();
        }
    }

    /// Ends all plugins, because the connection to the host has closed.
    pub(super) fn lose_all_plugins(&mut self, reason: &str) {
        let plugins: Vec<_> = self.code.running.keys().cloned().collect();
        for plugin in plugins {
            self.lose_plugin(&plugin, reason);
        }
    }

    /// Closes the views of a plugin that has ended, except those with something unfinished.
    pub(super) fn lose_plugin(&mut self, plugin: &str, reason: &str) {
        if self.code.running.remove(plugin).is_none() {
            return;
        }
        self.withdraw(plugin, None);
        self.guides.close_of(plugin);
        self.code.shown.take_if(|(own, _)| own == plugin);
        for file in &mut self.files {
            if let Some(view) = file.plugin_view.as_deref_mut().filter(|view| view.plugin == plugin)
            {
                view.has_ended = true;
            }
        }
        let is_over = |file: &File| {
            let is_own = file.plugin_view.as_deref().is_some_and(|view| view.plugin == plugin);
            is_own && !file.is_modified()
        };
        while let Some(index) = self.files.iter().position(is_over) {
            self.close_view(index);
        }
        if self.code.guides().any(|guide| guide == plugin) {
            // Another window has started it. This one starts it again for its next key sequence.
            if !self.code.has_focus {
                return;
            }
            self.guides.stop(plugin);
        }
        self.message = plain_name(reason);
    }

    /// Adds a question of a plugin, which opens in the minibuffer when it is due.
    fn ask_for_plugin(
        &mut self,
        plugin: &str,
        question: QuestionId,
        label: &str,
        form: Form,
    ) -> Vec<Effect> {
        self.withdraw(plugin, Some(question));
        let end = if form == Form::Confirmation { " (y/n) " } else { "" };
        let label = format!("{}{end}", plain_name(label));
        let input = match &form {
            Form::Text { initial } => plain_name(initial),
            Form::File => "~/".into(),
            Form::Hidden | Form::Confirmation | Form::Choice { .. } | Form::Search => String::new(),
        };
        let Some(purpose) = Choices::purpose(plugin, question, form) else {
            return self.end_wrong_plugin(plugin);
        };
        let prompt = Prompt::new(label, input, purpose);
        if !self.is_due(&prompt) {
            let name = self.name_of_plugin(plugin);
            let start = self.code.start_of(plugin);
            let start = start.map_or_default(|start| format!(". M-x {start} shows it"));
            self.message = format!("{name} has a question{start}");
        }
        self.questions.push_back(prompt);
        if self.pending.is_empty() {
            self.ask_next();
        }
        Vec::new()
    }

    /// Runs a program for a plugin in the terminal.
    fn run_for_plugin(
        &mut self,
        plugin: &str,
        request: RequestId,
        Program { name, arguments, folder }: Program,
    ) -> Vec<Effect> {
        let words = std::iter::once(name).chain(arguments).collect();
        let mut effects = self.run_in_terminal(Input::Command { folder, words });
        let done = ToPlugin::Replied { request, result: Ok(Outcome::Done) };
        effects.extend(self.tell_plugin(plugin, done));
        effects
    }

    /// Whether a prompt can open now. A question of a plugin waits while the user works elsewhere, so
    /// that it never gets the keys for a file.
    pub(super) fn is_due(&self, prompt: &Prompt) -> bool {
        prompt.purpose.of_plugin().is_none_or(|(plugin, _)| self.is_expected(plugin))
    }

    /// Whether the user is working with a plugin, so that it can take the keyboard focus.
    fn is_expected(&self, plugin: &str) -> bool {
        let view = self.file().plugin_view.as_deref().filter(|_| !self.in_pane);
        view.is_some_and(|view| view.plugin == plugin)
            || self.code.expected.as_deref() == Some(plugin)
    }

    /// Removes a question of a plugin, or all of them.
    fn withdraw(&mut self, plugin: &str, question: Option<QuestionId>) {
        let is_old = |prompt: &Prompt| {
            let asked = prompt.purpose.of_plugin();
            asked.is_some_and(|(own, id)| own == plugin && question.is_none_or(|one| one == id))
        };
        self.questions.retain(|prompt| !is_old(prompt));
        self.prompt.take_if(|prompt| is_old(prompt));
    }

    /// Sends the answer to a question. Without one, the user has canceled it.
    pub(super) fn answer_plugin(
        &mut self,
        plugin: &str,
        question: QuestionId,
        answer: Option<Answer>,
    ) -> Vec<Effect> {
        self.code.expected = Some(plugin.to_owned());
        self.tell_plugin(plugin, ToPlugin::Answered { question, answer }).into_iter().collect()
    }

    /// Sends the text of a prompt to the plugin that has asked.
    pub(super) fn finish_plugin_prompt(
        &mut self,
        plugin: String,
        question: QuestionId,
        form: &Form,
        input: String,
    ) -> Vec<Effect> {
        match form {
            Form::File => {
                self.code.expected = Some(plugin.clone());
                let path = path::from_prompt(Some("~"), &input);
                vec![to_host(Call::OpenForPlugin { plugin, question: question.0, path })]
            }
            Form::Hidden => self.answer_plugin(&plugin, question, Some(Answer::Hidden(input))),
            _ => self.answer_plugin(&plugin, question, Some(Answer::Text(input))),
        }
    }

    /// Opens a web page for a plugin. The address could carry something to its server, so this needs
    /// the right to use the network.
    fn browse_for_plugin(&mut self, plugin: &str, page: String) -> Vec<Effect> {
        let code = self.code.active.iter().find(|code| code.id == plugin);
        let is_allowed = code.is_some_and(|code| code.rights.contains(&Right::Network));
        let is_page = ["https://", "http://"].iter().any(|start| page.starts_with(start));
        if is_allowed && is_page && !page.contains(char::is_control) {
            return vec![Effect::Browse(page)];
        }
        let name = self.name_of_plugin(plugin);
        self.message = format!("{name} is not allowed to open this page");
        Vec::new()
    }

    /// Reports the visible lines to the plugin of the current view, if they have changed, and the
    /// pending keys to the plugins that list what can follow. The window calls this after each frame.
    pub fn after_screen(&mut self) -> Vec<Effect> {
        let mut effects = self.tell_pending();
        let file = self.file();
        let view = file.plugin_view.as_deref().filter(|view| !view.has_ended);
        let shown = view.map(|view| {
            let line = |line: usize| u32::try_from(line.min(view.height())).unwrap_or(u32::MAX);
            let lines = file.view.lines();
            let message = ToPlugin::Shown {
                view: view.id,
                first: line(lines.start),
                end: line(lines.end),
                is_read: self.code.has_focus && !self.in_pane,
                changes: view.changes,
            };
            (view.plugin.clone(), message)
        });
        if self.code.shown == shown {
            return effects;
        }
        let old = std::mem::replace(&mut self.code.shown, shown.clone());
        if let Some((plugin, ToPlugin::Shown { view, .. })) = old
            && !matches!(&shown, Some((own, ToPlugin::Shown { view: new, .. })) if (own, new) == (&plugin, &view))
            && let Some(index) = self.view(&plugin, view)
        {
            let changes = self.files[index].plugin_view.as_ref().map_or(0, |view| view.changes);
            let gone = ToPlugin::Shown { view, first: 0, end: 0, is_read: false, changes };
            effects.extend(self.tell_plugin(&plugin, gone));
        }
        if let Some((plugin, message)) = shown {
            effects.extend(self.tell_plugin(&plugin, message));
        }
        effects
    }
}
