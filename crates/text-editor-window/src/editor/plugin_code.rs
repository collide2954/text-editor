//! The commands, the views and the questions of plugins with code. The code runs on the host.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use jiff::tz::TimeZone;
use text_editor_interface::text::plain_name;
use text_editor_interface::{
    Answer, Call as PluginCall, Form, FromPlugin, LARGEST_PAGE, Line, Outcome, PageFormat, Place,
    Program, Project, QuestionId, RequestId, ToPlugin, View, ViewId, decode, encode,
};
use text_editor_plugin::{CodeCommand, GUIDE, Right};
use text_editor_protocol::{Answer as HostAnswer, Call, PluginVersion, Problem, Request};

use super::choices::Choices;
use super::documents::{Cursor, Followed, Revealed};
use super::prompts::{Prompt, Purpose};
use super::questions::Blocked;
use super::reading::Cover;
use super::{CANCEL, Editor, Effect, UNANSWERED, Waiting, explain};
use crate::catalog;
use crate::file::File;
use crate::key::{Key, Name};
use crate::path;
use crate::picture::{Picture, Shades};
use crate::plugin_view::{AllPictures, PluginView};
use crate::plugins::Code;
use crate::question::list;
use crate::terminal::Input;

/// The keys of the plugin commands in one kind of view.
pub(super) type Keys = HashMap<Vec<Key>, String>;

/// The last message about the visible lines of each view that the window shows.
type Shown = BTreeMap<(String, ViewId), ToPlugin>;

/// The code of a plugin that runs for this window.
#[derive(Debug, Default)]
pub(super) struct Running {
    name: String,
    /// The messages for the plugin until the host has started its code, and `None` after that.
    waiting: Option<Vec<ToPlugin>>,
    /// The number for the mode line.
    count: u32,
    /// The reason to ask before the window closes.
    unfinished: Option<String>,
    pub followed: Followed,
    /// The width for its views that the plugin knows.
    width: u16,
}

/// The plugins with code.
#[derive(Debug)]
pub(super) struct PluginCode {
    /// The commands and the rights of the active plugins.
    pub active: Vec<Code>,
    /// The keys by the ID of the plugin and the kind of the view.
    keys: HashMap<(String, String), Keys>,
    /// The keys for the files, by the ID of the plugin.
    file_keys: HashMap<String, Keys>,
    pub running: BTreeMap<String, Running>,
    /// The pictures of the running plugins.
    pub pictures: AllPictures,
    /// Whether the window has the keyboard focus.
    has_focus: bool,
    shown: Shown,
    /// The plugin of the last command or answer, until the next key. Its questions open at once.
    pub expected: Option<String>,
    pub revealed: Option<Revealed>,
    /// The view that a plugin has shown during a prompt. It is shown after the prompt closes.
    late: Option<(String, ViewId)>,
}

impl Default for PluginCode {
    fn default() -> Self {
        Self {
            active: Vec::new(),
            keys: HashMap::new(),
            file_keys: HashMap::new(),
            running: BTreeMap::new(),
            pictures: AllPictures::new(),
            has_focus: true,
            shown: Shown::new(),
            expected: None,
            revealed: None,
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

    fn has_right(&self, plugin: &str, right: Right) -> bool {
        let code = self.active.iter().find(|code| code.id == plugin);
        code.is_some_and(|code| code.rights.contains(&right))
    }

    /// Returns the name of the command that shows a plugin from anywhere.
    fn start_of(&self, plugin: &str) -> Option<&str> {
        let code = self.active.iter().find(|code| code.id == plugin)?;
        let mut commands = code.commands.iter();
        let general = commands.find(|command| command.views.is_empty() && !command.files);
        general.map(|command| command.name.as_str())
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
        self.revealed = None;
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

/// Returns a count for a message to a plugin.
pub(super) fn number(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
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
        self.registers.is_current = false;
        if !has_focus {
            self.guides.close();
            self.journaling.is_due = true;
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
        self.code.file_keys.clear();
        for code in &active {
            for CodeCommand { name, views, files, keys, .. } in &code.commands {
                let keys: Vec<_> = keys.iter().filter_map(|keys| read_keys(keys)).collect();
                let bound = || keys.iter().map(|keys| (keys.clone(), name.clone()));
                for view in views {
                    let own = self.code.keys.entry((code.id.clone(), view.clone())).or_default();
                    own.extend(bound());
                }
                if *files {
                    self.code.file_keys.entry(code.id.clone()).or_default().extend(bound());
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

    /// Returns the view of a plugin that has the keyboard focus.
    fn focused_view(&self) -> Option<&PluginView> {
        if self.in_pane {
            return self.covering_view().map(|own| &own.view);
        }
        self.file().plugin_view.as_deref()
    }

    /// Returns the keys of the plugin that has the current view.
    pub(super) fn plugin_keys(&self) -> Option<&Keys> {
        let view = self.focused_view()?;
        self.code.keys_of(&view.plugin, &view.kind)
    }

    /// Returns the keys of the plugin commands for the visible file.
    pub(super) fn document_keys(&self) -> impl Iterator<Item = (&Vec<Key>, &String)> {
        self.plugins_here().filter_map(|code| self.code.file_keys.get(&code.id)).flatten()
    }

    /// Returns the command of a plugin for the visible file that has the pressed keys.
    pub(super) fn document_command(&self) -> Option<String> {
        let mut keys = self.document_keys();
        keys.find(|(keys, _)| **keys == self.pending).map(|(_, command)| command.clone())
    }

    /// Whether the pressed keys are the start of those for a command from [`Self::document_command`].
    pub(super) fn starts_document_command(&self) -> bool {
        self.document_keys().any(|(keys, _)| keys.starts_with(&self.pending))
    }

    /// Whether the cursor is in a view of a plugin without an input.
    pub(super) fn in_plugin_list(&self) -> bool {
        self.focused_view().is_some_and(|view| !view.has_input())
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
        let own = self.focused_view().filter(|view| view.plugin == plugin);
        let is_here = own.is_some_and(|view| command.views.contains(&view.kind));
        let document = self.place_in_document(&plugin).filter(|_| command.files && !is_here);
        if document.is_none() && (command.files || !command.views.is_empty()) {
            if !is_here {
                let place = if command.files { files_of(code) } else { plugin_name };
                self.message = format!("This command does not work here, only in {place}");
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
            let cursor = document.and_then(|_| self.cursor_in_file());
            return self.ask_for_project(plugin, name, cursor);
        }
        let command = name.to_owned();
        let message = match document {
            Some(place) => ToPlugin::RunAt { command, place, project: None },
            None => ToPlugin::Run { command, place },
        };
        self.send_command(&plugin, name, message)
    }

    /// Requests the project of the current file or folder for a command. With a cursor, the plugin
    /// has the text of the file, so the user does not have to save it.
    fn ask_for_project(
        &mut self,
        plugin: String,
        command: &str,
        cursor: Option<Cursor>,
    ) -> Vec<Effect> {
        let path = self.file().path().to_owned();
        if path.is_empty() {
            self.message = "This command needs a file or folder".into();
            return Vec::new();
        }
        if cursor.is_none() && !self.is_saved_for(Blocked::PluginCommand(command.to_owned())) {
            return Vec::new();
        }
        let command = command.to_owned();
        let waiting = Waiting::ProjectFor { plugin: plugin.clone(), command, cursor };
        vec![self.send(Call::ProjectFor { plugin, path }, waiting)]
    }

    /// Runs a command of a plugin in a project.
    pub(super) fn receive_project(
        &mut self,
        plugin: &str,
        command: String,
        cursor: Option<Cursor>,
        result: Result<HostAnswer, Problem>,
    ) -> Vec<Effect> {
        match result {
            Ok(HostAnswer::Project { folder, path, environment }) => {
                let project = Project { folder, path, environment };
                let name = command.clone();
                let message = match cursor {
                    Some(cursor) => {
                        let Some(place) = self.place_of_cursor(cursor) else { return Vec::new() };
                        ToPlugin::RunAt { command, place, project: Some(project) }
                    }
                    None => ToPlugin::RunIn { command, project },
                };
                self.send_command(plugin, &name, message)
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
        effects.extend(self.tell_documents());
        effects.extend(self.tell_plugin(plugin, message));
        effects
    }

    /// Returns the place of the cursor in the current view.
    fn place_in(&self, view: &PluginView) -> Place {
        let file = self.file();
        if let Some(own) = self.covering_view().filter(|_| self.in_pane) {
            let line = own.text.line();
            let (view, item) = (view.id, view.item(line));
            return Place { view, line: number(line), item, input: None, cursor: None };
        }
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
        let width = u16::try_from(self.file_extent().cells).unwrap_or(u16::MAX);
        let running = Running { name, waiting: Some(Vec::new()), width, ..Running::default() };
        self.code.running.insert(plugin.to_owned(), running);
        let call = Call::StartPlugin {
            plugin: plugin.to_owned(),
            zone: TimeZone::system().iana_name().unwrap_or("UTC").to_owned(),
            width,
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

    /// Returns the width of the narrowest pane with a view of a plugin.
    fn width_of_views(&self, plugin: &str) -> Option<usize> {
        let is_own = |(_, file): &(usize, &File)| {
            let view = file.plugin_view.as_deref();
            file.is_visible() && view.is_some_and(|view| view.plugin == plugin)
        };
        let files = self.files.iter().enumerate().filter(is_own);
        let files = files.map(|(index, _)| self.width_of(index));
        let tool = self.covering_view().filter(|own| own.view.plugin == plugin);
        files.chain(tool.map(|_| self.tool_extent().cells)).min()
    }

    /// Reports the width of its views to each plugin that knows another one. After a change of the window,
    /// a plugin without a visible view gets the width of the pane that would show it.
    pub(super) fn tell_widths(&mut self, has_new_window: bool) -> Vec<Effect> {
        let hidden = has_new_window.then(|| self.file_extent().cells);
        let width = |(plugin, running): (&String, &Running)| {
            let width = u16::try_from(self.width_of_views(plugin).or(hidden)?).unwrap_or(u16::MAX);
            (width != running.width).then(|| (plugin.clone(), width))
        };
        let news: Vec<_> = self.code.running.iter().filter_map(width).collect();
        let tell = |(plugin, width): (String, u16)| {
            self.code.running.get_mut(&plugin)?.width = width;
            self.tell_plugin(&plugin, ToPlugin::Resized { width })
        };
        news.into_iter().filter_map(tell).collect()
    }

    pub(super) fn view(&self, plugin: &str, id: ViewId) -> Option<usize> {
        self.files.iter().position(|file| {
            let view = file.plugin_view.as_deref();
            view.is_some_and(|view| view.plugin == plugin && view.id == id && !view.has_ended)
        })
    }

    /// Handles a message of a plugin about something that it adds to an open file.
    fn hear_about_document(&mut self, plugin: &str, message: FromPlugin) {
        match message {
            FromPlugin::Blocks { document, changes, blocks } => {
                self.receive_blocks(plugin, document, changes, blocks);
            }
            FromPlugin::Buttons { document, changes, buttons } => {
                self.receive_buttons(plugin, document, changes, buttons);
            }
            FromPlugin::Reveal { document, block } => self.reveal_block(plugin, document, block),
            FromPlugin::DocumentStatus { document, state, note } => {
                self.receive_document_status(plugin, document, &[state, note]);
            }
            _ => {}
        }
    }

    /// Handles a message of a plugin.
    pub(super) fn hear_plugin(&mut self, plugin: &str, message: &[u8]) -> Vec<Effect> {
        let Some(running) = self.code.running.get_mut(plugin) else { return Vec::new() };
        let Ok(message) = decode(message) else { return self.end_wrong_plugin(plugin) };
        match message {
            FromPlugin::Open(view) => {
                if self.pane_view(plugin, view.id).is_some() {
                    return self.end_wrong_plugin(plugin);
                }
                self.open_view(plugin, view);
            }
            FromPlugin::OpenBelow(view) => {
                if self.view(plugin, view.id).is_some() {
                    return self.end_wrong_plugin(plugin);
                }
                self.open_below(plugin, view);
            }
            FromPlugin::Change { view, first, end, lines } => {
                if !self.change_lines(plugin, view, first..end, lines) {
                    return self.end_wrong_plugin(plugin);
                }
            }
            FromPlugin::Strips { view, strips } => {
                self.change_plugin_view(plugin, view, |view| view.set_beside(strips));
            }
            FromPlugin::Status { view, status, is_unfinished } => {
                self.change_plugin_view(plugin, view, |view| {
                    (view.status, view.is_unfinished) = (plain_name(&status), is_unfinished);
                });
            }
            FromPlugin::Edit { view, old, new, cursor } => {
                if let Some(index) = self.view(plugin, view) {
                    let cursor = cursor.and_then(|cursor| usize::try_from(cursor).ok());
                    self.files[index].edit_input(&old, &new, cursor);
                }
            }
            FromPlugin::Show { view } => {
                self.code.late = Some((plugin.to_owned(), view));
                if !self.is_in_command() {
                    self.show_late_view();
                }
            }
            FromPlugin::Go { view, line, cell } => self.go_in_view(plugin, view, line, cell),
            FromPlugin::Point { view, line, cell } => self.point_in_view(plugin, view, line, cell),
            FromPlugin::Peek { view } => self.peek(plugin, view),
            FromPlugin::Close { view } => {
                if let Some(number) = self.pane_view(plugin, view) {
                    return self.close_pane_view(number).into_iter().collect();
                }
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
            FromPlugin::OpenPage { format, content } => {
                return self.open_page_for_plugin(plugin, format, content);
            }
            FromPlugin::Picture { picture, width, height, pixels } => {
                match Picture::new(width, height, pixels) {
                    Some(pixels) => {
                        let own = self.code.pictures.entry(plugin.to_owned()).or_default();
                        own.insert(picture, Shades::new(pixels));
                    }
                    None => return self.end_wrong_plugin(plugin),
                }
            }
            FromPlugin::Forget { picture } => {
                if let Some(own) = self.code.pictures.get_mut(plugin) {
                    own.remove(&picture);
                }
            }
            message @ (FromPlugin::Blocks { .. }
            | FromPlugin::Buttons { .. }
            | FromPlugin::Reveal { .. }
            | FromPlugin::DocumentStatus { .. }) => self.hear_about_document(plugin, message),
            FromPlugin::GoIn { document, changes, position } => {
                self.go_in(plugin, document, changes, position);
            }
            FromPlugin::Replace { document, changes, start, end, text } => {
                return self.replace_for_plugin(plugin, document, changes, start..end, &text);
            }
            FromPlugin::Unfinished(reason) => {
                running.unfinished = reason.map(|reason| plain_name(&reason));
            }
            FromPlugin::Call { request, call } => {
                return self.call_for_plugin(plugin, request, call);
            }
            FromPlugin::Guide(guide) => self.show_guide(plugin, guide),
        }
        Vec::new()
    }

    /// Handles a call of a plugin that needs the window. The host answers the other calls.
    fn call_for_plugin(
        &mut self,
        plugin: &str,
        request: RequestId,
        call: PluginCall,
    ) -> Vec<Effect> {
        match call {
            PluginCall::RunInTerminal(program) => self.run_for_plugin(plugin, request, program),
            PluginCall::OpenDocument { path } => self.open_document(plugin, request, path),
            _ => Vec::new(),
        }
    }

    /// Replaces lines of a view. Returns whether the view has these lines.
    fn change_lines(
        &mut self,
        plugin: &str,
        id: ViewId,
        lines: Range<u32>,
        new: Vec<Line>,
    ) -> bool {
        let place = |line: u32| usize::try_from(line).unwrap_or(usize::MAX);
        let mut is_valid = true;
        self.change_plugin_view(plugin, id, |view| {
            is_valid = view.change(place(lines.start)..place(lines.end), new);
        });
        is_valid
    }

    /// Moves the cursor of a view to a cell of a line.
    fn go_in_view(&mut self, plugin: &str, id: ViewId, line: u32, cell: u16) {
        let rows = self.file_extent().rows;
        let line = usize::try_from(line).unwrap_or(usize::MAX);
        match self.view(plugin, id) {
            Some(index) => self.files[index].go_to_cell(line, cell.into(), rows),
            None => self.go_in_pane(plugin, id, line, cell.into()),
        }
    }

    fn point_in_view(&mut self, plugin: &str, id: ViewId, line: u32, cell: u16) {
        let line = usize::try_from(line).unwrap_or(usize::MAX);
        match self.view(plugin, id) {
            Some(index) => self.files[index].point_to_cell(line, cell.into()),
            None => self.go_in_pane(plugin, id, line, cell.into()),
        }
    }

    /// Changes a view of a plugin, which is in place of a file or in the pane.
    fn change_plugin_view(
        &mut self,
        plugin: &str,
        id: ViewId,
        change: impl FnOnce(&mut PluginView),
    ) {
        if let Some(index) = self.view(plugin, id) {
            self.files[index].change_view(change);
        } else if let Some(number) = self.pane_view(plugin, id)
            && let Some(own) = self.covers.views.get_mut(&number)
        {
            own.change(change);
        }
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
        self.forget_shown(plugin, id);
        if let Some(index) = old {
            self.files[index].renew(view, &input);
        } else {
            let width = self.file_extent().cells;
            self.files.push(File::of_view(view, &input, width));
        }
    }

    /// Reports the visible lines of a view again, because its plugin counts the changes from here.
    pub(super) fn forget_shown(&mut self, plugin: &str, id: ViewId) {
        self.code.shown.remove(&(plugin.to_owned(), id));
    }

    /// Shows the view that a plugin has shown during a prompt, after the prompt has closed. A view
    /// does not get the keyboard focus while the user works elsewhere, because it would get the keys
    /// for a file.
    pub(super) fn show_late_view(&mut self) {
        if self.prompt.is_none()
            && let Some((plugin, view)) = self.code.late.take()
        {
            let is_expected = self.is_expected(&plugin);
            if let Some(number) = self.pane_view(&plugin, view) {
                if is_expected {
                    self.read_in(Cover::View(number));
                } else {
                    self.peek(&plugin, view);
                }
            } else if let Some(index) = self.view(&plugin, view) {
                if is_expected {
                    self.in_pane = false;
                    self.show(index);
                    self.file_mut().follows = true;
                } else if !self.files[index].is_visible() {
                    self.message = format!("{} is open. C-x b shows it", self.files[index].name());
                }
            }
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
        if self.in_documentation() {
            self.close_documentation();
        } else if self.in_pane || self.file().plugin_view.is_none() && !self.in_git_list() {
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

    /// Closes the views of a plugin that has ended, except those with something unfinished. The plugin
    /// gets no message about it.
    pub(super) fn lose_plugin(&mut self, plugin: &str, reason: &str) {
        if self.code.running.remove(plugin).is_none() {
            return;
        }
        self.withdraw(plugin, None);
        self.guides.close_of(plugin);
        self.code.shown.retain(|(own, _), _| own != plugin);
        self.lose_pane_views(plugin);
        self.clear_documents(plugin);
        self.code.pictures.remove(plugin);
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
        let label = plain_name(label);
        let label = match form {
            Form::Confirmation => format!("{label} (y/n) "),
            // The plugin could leave this out.
            Form::Folder => {
                let name = self.name_of_plugin(plugin);
                format!("{} ({name} can read it from now on): ", label.trim_end_matches([':', ' ']))
            }
            _ => label,
        };
        let input = match &form {
            Form::Text { initial } => plain_name(initial),
            Form::File | Form::Folder => "~/".into(),
            Form::Hidden
            | Form::Confirmation
            | Form::Choice { .. }
            | Form::Search
            | Form::Recall { .. } => String::new(),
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
        if !self.is_in_command() {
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
        effects.extend(self.answer_call(plugin, request, Ok(Outcome::Done)));
        effects
    }

    /// Whether a prompt can open now. A question of a plugin waits while the user works elsewhere, so
    /// that it never gets the keys for a file.
    pub(super) fn is_due(&self, prompt: &Prompt) -> bool {
        prompt.purpose.of_plugin().is_none_or(|(plugin, _)| self.is_expected(plugin))
    }

    /// Whether the user is working with a plugin, so that it can take the keyboard focus.
    fn is_expected(&self, plugin: &str) -> bool {
        self.focused_view().is_some_and(|view| view.plugin == plugin)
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
            Form::File | Form::Folder => {
                self.code.expected = Some(plugin.clone());
                let path = path::from_prompt(Some("~"), &input);
                let is_folder = *form == Form::Folder;
                vec![to_host(Call::OpenForPlugin { plugin, question: question.0, path, is_folder })]
            }
            Form::Hidden => self.answer_plugin(&plugin, question, Some(Answer::Hidden(input))),
            _ => self.answer_plugin(&plugin, question, Some(Answer::Text(input))),
        }
    }

    /// Opens a web page for a plugin. The address could carry something to its server, so this needs
    /// the right to use the network.
    fn browse_for_plugin(&mut self, plugin: &str, page: String) -> Vec<Effect> {
        let is_page = ["https://", "http://"].iter().any(|start| page.starts_with(start));
        if self.code.has_right(plugin, Right::Network)
            && is_page
            && !page.contains(char::is_control)
        {
            return vec![Effect::Browse(page)];
        }
        let name = self.name_of_plugin(plugin);
        self.message = format!("{name} is not allowed to open this page");
        Vec::new()
    }

    /// Opens a page that a plugin has made. It can connect to other computers, so this needs a right,
    /// and it opens only while the user waits for it.
    fn open_page_for_plugin(
        &mut self,
        plugin: &str,
        format: PageFormat,
        content: Vec<u8>,
    ) -> Vec<Effect> {
        if content.len() > LARGEST_PAGE {
            return self.end_wrong_plugin(plugin);
        }
        let name = self.name_of_plugin(plugin);
        if !self.code.has_right(plugin, Right::Browser) {
            self.message = format!("{name} is not allowed to open this page");
        } else if self.code.expected.as_deref() != Some(plugin) {
            self.message = format!("A page of {name} did not open, because you pressed a key");
        } else {
            return vec![Effect::OpenPage(format, content)];
        }
        Vec::new()
    }

    /// Returns the visible lines of each view that the window shows.
    fn shown_views(&self) -> Shown {
        let entry = |view: &PluginView, lines: Range<usize>, is_active: bool| {
            let line = |line: usize| number(line.min(view.height()));
            let shown = ToPlugin::Shown {
                view: view.id,
                first: line(lines.start),
                end: line(lines.end),
                is_read: self.code.has_focus && is_active,
                changes: view.changes,
            };
            ((view.plugin.clone(), view.id), shown)
        };
        let views = self.files.iter().enumerate().filter_map(|(index, file)| {
            let view = file.plugin_view.as_deref().filter(|view| !view.has_ended)?;
            let is_active = index == self.current && !self.in_pane;
            file.is_visible().then(|| entry(view, file.shown(), is_active))
        });
        let below = self.covering_view();
        let below = below.map(|own| entry(&own.view, own.text.view.shown(), self.in_pane));
        views.chain(below).collect()
    }

    /// Reports the changes of the open files, the pending keys, and the visible lines of the views. The
    /// window calls this after each frame.
    pub fn after_screen(&mut self) -> Vec<Effect> {
        let mut effects = self.tell_documents();
        effects.extend(self.tell_pending());
        effects.extend(self.tell_sizes(false));
        let shown = self.shown_views();
        let old = std::mem::replace(&mut self.code.shown, shown.clone());
        for ((plugin, view), _) in old.iter().filter(|(own, _)| !shown.contains_key(own)) {
            let changes = self.view(plugin, *view).map(|index| &self.files[index]);
            let changes = changes.and_then(|file| Some(file.plugin_view.as_ref()?.changes));
            let below =
                || Some(self.covers.views.get(&self.pane_view(plugin, *view)?)?.view.changes);
            if let Some(changes) = changes.or_else(below) {
                let view = *view;
                let gone = ToPlugin::Shown { view, first: 0, end: 0, is_read: false, changes };
                effects.extend(self.tell_plugin(plugin, gone));
            }
        }
        for (own, message) in shown.into_iter().filter(|(own, new)| old.get(own) != Some(new)) {
            effects.extend(self.tell_plugin(&own.0, message));
        }
        effects
    }
}

/// Returns the files that the code of a plugin can read, for a message.
fn files_of(code: &Code) -> String {
    let names: Vec<_> = code.files.iter().map(|extension| format!(".{extension}")).collect();
    format!("{} files", list(&names, "and"))
}
