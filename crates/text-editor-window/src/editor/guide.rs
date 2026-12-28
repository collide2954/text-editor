//! The list above the minibuffer with the keys that can follow an incomplete key sequence. A plugin
//! writes the list, and the editor opens and closes it.

use std::collections::{BTreeSet, HashMap};
use std::{mem, slice};

use text_editor_interface::text::plain_name;
use text_editor_interface::{Binding, Guide, Pending, ToPlugin};
use text_editor_plugin::GUIDE;

use super::plugin_code::Keys;
use super::{Editor, Effect, shown};
use crate::command::Command;
use crate::key::Key;
use crate::plugin_view::guide_row;
use crate::screen::Row;
use crate::terminal::height;

/// The incomplete key sequence, and the list for it.
#[derive(Debug, Default)]
pub(super) struct Guides {
    /// The number of the last message about a sequence.
    number: u32,
    /// The sequence in this message, until it ends.
    told: Option<Told>,
    /// Whether the last sequence has ended, and no message has told the plugins yet.
    has_ended: bool,
    open: Option<Open>,
    /// The plugins that have stopped. A key sequence does not start them again.
    stopped: BTreeSet<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct Told {
    keys: Vec<Key>,
    message: Pending,
}

/// The visible list.
#[derive(Debug)]
struct Open {
    plugin: String,
    number: u32,
    rows: Vec<Row>,
    note: String,
}

impl Guides {
    /// Closes the list, because the key sequence has ended.
    pub fn close(&mut self) {
        self.open = None;
        self.has_ended |= self.told.take().is_some();
    }

    /// Returns the text for the right end of the minibuffer.
    pub fn note(&self) -> Option<&str> {
        self.open.as_ref().map(|open| open.note.as_str())
    }

    /// Closes the list of a plugin.
    pub fn close_of(&mut self, plugin: &str) {
        self.open.take_if(|open| open.plugin == plugin);
    }

    /// Records that a plugin has stopped by itself.
    pub fn stop(&mut self, plugin: &str) {
        self.stopped.insert(plugin.to_owned());
    }

    /// Lets a key sequence start all plugins again.
    pub fn renew(&mut self) {
        self.stopped.clear();
    }
}

/// Returns the maximum number of lines above the minibuffer in a window with `rows` rows. This is a
/// quarter of them, which leaves at least one row to the pane below the file.
pub(super) fn most_lines(rows: usize) -> usize {
    (rows / 4).min(height(rows) - 1)
}

impl Editor {
    /// Returns the rows of the visible list in a window with `rows` rows.
    pub(super) fn guide_rows(&self, rows: usize) -> &[Row] {
        let Some(Open { rows: all, .. }) = &self.guides.open else { return &[] };
        &all[..all.len().min(most_lines(rows))]
    }

    /// Shows the list of a plugin, unless it is for an older key sequence.
    pub(super) fn show_guide(&mut self, plugin: &str, guide: Guide) {
        let Guide { number, lines, note } = guide;
        if self.guides.told.as_ref().is_none_or(|told| told.message.number != number) {
            return;
        }
        if lines.is_empty() {
            self.guides.close_of(plugin);
            return;
        }
        let width = self.size.1;
        let rows = lines.into_iter().map(|line| guide_row(line, width)).collect();
        let (plugin, note) = (plugin.to_owned(), plain_name(&note));
        self.guides.open = Some(Open { plugin, number, rows, note });
    }

    /// Sends the pending keys to the plugins that list what can follow, if the keys have changed.
    /// This starts the code of these plugins.
    pub(super) fn tell_pending(&mut self) -> Vec<Effect> {
        let Guides { told: old, has_ended, .. } = &self.guides;
        if !self.is_waiting() && old.is_none() && !has_ended {
            return Vec::new();
        }
        let plugins: Vec<_> = self.code.guides().map(str::to_owned).collect();
        if plugins.is_empty() {
            return Vec::new();
        }
        let sequence = self.sequence();
        // The keys of the list itself belong to the sequence before them.
        if sequence.is_none() && self.guide_keys().is_none() {
            self.guides.close();
        }
        let new = sequence.filter(|new| {
            self.guides.told.as_ref().is_none_or(|told| {
                let number = told.message.number;
                told.keys != new.keys || told.message != Pending { number, ..new.message.clone() }
            })
        });
        let mut messages = Vec::new();
        if mem::take(&mut self.guides.has_ended) {
            messages.push(None);
        }
        if let Some(mut new) = new {
            self.guides.number = self.guides.number.wrapping_add(1);
            new.message.number = self.guides.number;
            messages.push(Some(new.message.clone()));
            self.guides.told = Some(new);
        }
        let mut effects = Vec::new();
        for plugin in &plugins {
            for message in &messages {
                let can_start = message.is_some() && !self.guides.stopped.contains(plugin);
                if can_start && !self.code.is_running(plugin) {
                    effects.push(self.start_plugin(plugin, None));
                }
                effects.extend(self.tell_plugin(plugin, ToPlugin::Pending(message.clone())));
            }
        }
        effects
    }

    /// Returns the pending keys with the commands that can follow, or `None` if there are none. An
    /// operator that waits for its target belongs to them. The keys for the terminal and for a
    /// prompt are never pending.
    fn sequence(&self) -> Option<Told> {
        let lines = most_lines(self.size.0);
        let is_idle = !self.is_waiting() || self.prompt.is_some() || self.ended.is_some();
        if is_idle || lines == 0 || !self.code.has_focus() {
            return None;
        }
        let number = |count: usize| u16::try_from(count).unwrap_or(u16::MAX);
        let message = Pending {
            number: 0,
            keys: self.pending(),
            next: self.following(),
            width: number(self.size.1),
            lines: number(lines),
        };
        (!message.next.is_empty()).then(|| Told { keys: self.pending.clone(), message })
    }

    /// Returns the commands whose keys start with the pending ones. This includes only keys that
    /// reach their command, because a view of a plugin and a listing have keys that take precedence.
    fn following(&self) -> Vec<Binding> {
        let of_plugin = self.plugin_keys().into_iter().flatten().filter_map(|(keys, name)| {
            Some((keys.as_slice(), name.as_str(), self.code.help_of(name)?))
        });
        let of_buffer = self.own_keys().map_or_default(bindings);
        let mut everywhere = bindings(&self.keys);
        for (keys, name) in self.document_keys() {
            // Of the commands with the same keys, only the first one can run.
            let is_taken = everywhere.iter().any(|(own, ..)| own == keys);
            if let Some(help) = self.code.help_of(name).filter(|_| !is_taken) {
                everywhere.push((keys, name, help));
            }
        }
        let of_mode = |is_first| self.mode_keys().map_or_default(|mode| mode.bindings(is_first));
        let mut tables = vec![of_mode(true), of_mode(false)];
        if let Some([.., key]) = self.operator_keys() {
            // Another key ends the operator, and its own last key stands for whole lines.
            tables[0].retain(|(keys, ..)| *keys != slice::from_ref(key));
            tables[0].push((slice::from_ref(key), "select lines", ""));
        } else {
            tables.insert(1, of_plugin.collect());
            tables.insert(2, of_buffer);
            tables.push(everywhere);
        }
        let mut found: Vec<Bound<'_>> = Vec::new();
        for mut table in tables {
            table.retain(|(keys, ..)| {
                keys.len() > self.pending.len() && keys.starts_with(&self.pending)
            });
            let is_free = |keys: &[Key]| {
                let mut own = table.iter().filter(|(other, ..)| *other != keys);
                let mut others = found.iter();
                !own.any(|(other, ..)| keys.starts_with(other))
                    && !others.any(|(other, ..)| keys.starts_with(other) || other.starts_with(keys))
            };
            let free: Vec<_> = table.iter().filter(|(keys, ..)| is_free(keys)).copied().collect();
            found.extend(free);
        }
        let next = found.into_iter().map(|(keys, command, help)| Binding {
            keys: shown(&keys[self.pending.len()..]),
            command: command.to_owned(),
            help: help.to_owned(),
        });
        let mut next: Vec<_> = next.collect();
        next.sort_by(|one, other| one.keys.cmp(&other.keys));
        next
    }

    /// Returns the keys that the visible list has itself, and the pending ones that can be among
    /// them.
    fn guide_keys(&self) -> Option<(&Keys, &[Key])> {
        let Guides { told: Some(told), open: Some(open), .. } = &self.guides else { return None };
        let rest = self.pending.strip_prefix(told.keys.as_slice())?;
        let is_current = open.number == told.message.number && !rest.is_empty();
        is_current.then_some((self.code.keys_of(&open.plugin, GUIDE)?, rest))
    }

    /// Runs the command of the visible list for the keys after the sequence, such as the one for its
    /// next page. The sequence stays pending. Returns `None` if the list does not have the keys.
    pub(super) fn press_in_guide(&mut self) -> Option<Vec<Effect>> {
        let (own, rest) = self.guide_keys()?;
        let Some(command) = own.get(rest).cloned() else {
            return own.keys().any(|keys| keys.starts_with(rest)).then(Vec::new);
        };
        let plugin = self.guides.open.as_ref()?.plugin.clone();
        self.pending.truncate(self.pending.len() - rest.len());
        let run = ToPlugin::Run { command, place: None };
        Some(self.tell_plugin(&plugin, run).into_iter().collect())
    }
}

/// The keys of a command, its name and its description.
type Bound<'a> = (&'a [Key], &'a str, &'a str);

fn bindings(table: &HashMap<Vec<Key>, Command>) -> Vec<Bound<'_>> {
    table.iter().map(|(keys, command)| (keys.as_slice(), command.name(), command.help())).collect()
}
